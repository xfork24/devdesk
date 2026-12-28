//! Where a database is, and how a connection to it is protected. The address of the deployment is
//! understood as PostgreSQL's own tools understand it, except that a certificate is always checked
//! completely when there is one.
use super::Outcome;
use postgres::config::{Config, Host};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{path::PathBuf, sync::Arc};

/// Who may vouch for the server.
#[derive(Debug, PartialEq)]
enum Authority {
    /// The authorities browsers trust, as this build knows them.
    Public,
    File(PathBuf),
}

#[derive(Debug, PartialEq)]
enum Protection {
    /// `sslmode=disable`: somebody decided this.
    Declined,
    Verified(Authority),
    /// The address says nothing about it.
    Unsaid,
}

pub(super) struct Address {
    pub config: Config,
    protection: Protection,
}

impl Address {
    pub fn parse(text: &str) -> Outcome<Self> {
        let (rest, mut said) = take(text, &["sslmode", "sslrootcert"]).ok_or("invalid_database")?;
        let mut config: Config = rest.parse().map_err(|_| "invalid_database")?;
        let (mode, authority) = (said.remove("sslmode"), said.remove("sslrootcert"));
        let named = authority.is_some();
        let authority = match authority.as_deref() {
            None | Some("system") => Authority::Public,
            Some(path) => Authority::File(path.into()),
        };
        let protection = match mode.as_deref() {
            Some("verify-full" | "require") => Protection::Verified(authority),
            None if named => Protection::Verified(authority),
            Some("disable") if !named => Protection::Declined,
            None | Some("prefer" | "allow") if !named => Protection::Unsaid,
            _ => return Err("invalid_database".into()),
        };
        if config.get_hosts().is_empty() {
            // The name a certificate has to carry, and what the driver asks for.
            for address in config.get_hostaddrs().to_vec() {
                config.host(&address.to_string());
            }
        }
        let address = Self { config, protection };
        if address.config.get_hosts().is_empty()
            || (address.unix() && matches!(address.protection, Protection::Verified(_)))
        {
            return Err("invalid_database".into());
        }
        Ok(address)
    }
    /// A socket of this machine has no packets that could be lost.
    pub fn unix(&self) -> bool {
        self.config
            .get_hosts()
            .iter()
            .any(|host| !matches!(host, Host::Tcp(_)))
    }
    /// One configuration for each server the address names. The driver would take the first one
    /// that answers, whatever has become of it.
    pub fn servers(&self) -> Vec<Config> {
        let (hosts, addresses) = (self.config.get_hosts(), self.config.get_hostaddrs());
        if hosts.len() < 2 {
            return vec![self.config.clone()];
        }
        let ports = self.config.get_ports();
        let one = |at: usize| {
            let mut one = Config::new();
            match &hosts[at] {
                Host::Tcp(name) => one.host(name),
                #[cfg(unix)]
                Host::Unix(path) => one.host_path(path),
            };
            addresses.get(at).map(|ip| one.hostaddr(*ip));
            ports.get(at).or(ports.first()).map(|port| one.port(*port));
            self.config.get_user().map(|user| one.user(user));
            self.config.get_password().map(|word| one.password(word));
            self.config.get_dbname().map(|name| one.dbname(name));
            self.config
                .get_options()
                .map(|options| one.options(options));
            self.config
                .get_application_name()
                .map(|name| one.application_name(name));
            one.target_session_attrs(self.config.get_target_session_attrs());
            one.channel_binding(self.config.get_channel_binding());
            one
        };
        (0..hosts.len()).map(one).collect()
    }
    /// The password and the data leave this machine readable, and nobody said that they may.
    pub fn exposed(&self) -> bool {
        self.protection == Protection::Unsaid && !self.local()
    }
    fn local(&self) -> bool {
        let addresses = self.config.get_hostaddrs();
        if !addresses.is_empty() {
            return addresses.iter().all(|ip| ip.is_loopback());
        }
        self.config.get_hosts().iter().all(|host| match host {
            Host::Tcp(name) => match name.parse::<std::net::IpAddr>() {
                Ok(ip) => ip.is_loopback(),
                Err(_) => name.eq_ignore_ascii_case("localhost"),
            },
            _ => true,
        })
    }
    /// Reads the file of the authority again for every connection, so that it can be replaced.
    pub fn tls(&self) -> Outcome<Option<Arc<ClientConfig>>> {
        let Protection::Verified(authority) = &self.protection else {
            return Ok(None);
        };
        let mut roots = RootCertStore::empty();
        match authority {
            Authority::Public => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
            Authority::File(path) => {
                for one in CertificateDer::pem_file_iter(path).map_err(|_| "database_authority")? {
                    let one = one.map_err(|_| "database_authority")?;
                    roots.add(one).map_err(|_| "database_authority")?;
                }
            }
        }
        if roots.is_empty() {
            return Err("database_authority".into());
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "database_authority")?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Some(Arc::new(config)))
    }
}

type Said = std::collections::BTreeMap<String, String>;

/// Takes the settings with these names out of an address, because the driver does not know them.
fn take(text: &str, names: &[&str]) -> Option<(String, Said)> {
    let mut said = Said::new();
    let mut keep = |key: &str, value: String| {
        let mine = names.contains(&key);
        // Said twice is not said clearly.
        (!mine || said.insert(key.to_owned(), value).is_none()).then_some(!mine)
    };
    if !text.starts_with("postgres://") && !text.starts_with("postgresql://") {
        let mut rest = String::new();
        for (key, value, raw) in pairs(text)? {
            if keep(&key, value)? {
                rest.push_str(raw);
                rest.push(' ');
            }
        }
        return Some((rest, said));
    }
    let Some((place, query)) = text.split_once('?') else {
        return Some((text.to_owned(), said));
    };
    let mut rest = vec![];
    for raw in query.split('&') {
        // A plus sign is itself here, not a space.
        let plain = raw.replace('+', "%2B");
        let (key, value) = url::form_urlencoded::parse(plain.as_bytes())
            .next()
            .unwrap_or_default();
        if keep(&key, value.into_owned())? {
            rest.push(raw);
        }
    }
    let rest = if rest.is_empty() {
        place.to_owned()
    } else {
        format!("{place}?{}", rest.join("&"))
    };
    Some((rest, said))
}

/// `key=value key='a value'`, each with the text it was read from.
fn pairs(text: &str) -> Option<Vec<(String, String, &str)>> {
    let mut found = vec![];
    let mut left = text.trim_start();
    while !left.is_empty() {
        let (key, after) = left.split_once('=')?;
        let after = after.trim_start();
        let quoted = after.starts_with('\'');
        let (mut value, mut escaped, mut end) = (String::new(), false, after.len());
        for (at, one) in after.char_indices().skip(usize::from(quoted)) {
            match one {
                _ if escaped => escaped = false,
                '\\' => {
                    escaped = true;
                    continue;
                }
                '\'' if quoted => {
                    end = at + 1;
                    break;
                }
                one if !quoted && one.is_whitespace() => {
                    end = at;
                    break;
                }
                _ => {}
            }
            value.push(one);
        }
        let used = left.len() - after.len() + end;
        found.push((key.trim().to_owned(), value, &left[..used]));
        left = left[used..].trim_start();
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Address {
        Address::parse(text).unwrap_or_else(|code| panic!("{text}: {code}"))
    }

    #[test]
    fn a_plain_connection_leaves_this_machine_only_if_somebody_said_so() {
        for (text, exposed) in [
            ("postgresql://u:p@127.0.0.1:5432/d", false),
            ("postgresql://u:p@localhost/d", false),
            ("postgresql://u:p@[::1]/d", false),
            ("host=/var/run/postgresql user=u", false),
            ("postgresql://u:p@db.example/d", true),
            ("postgresql://u:p@10.0.0.5/d?sslmode=prefer", true),
            ("postgresql://u:p@localhost,db.example/d", true),
            // The name is only for the certificate. The packets go to the tunnel.
            ("postgresql://u:p@db.example/d?hostaddr=127.0.0.1", false),
            ("postgresql://u:p@localhost/d?hostaddr=10.0.0.5", true),
            ("postgresql://u:p@db.example/d?sslmode=disable", false),
            ("postgresql://u:p@db.example/d?sslmode=verify-full", false),
            (
                "host=db.example user=u password='a b' sslmode=disable",
                false,
            ),
        ] {
            assert_eq!(read(text).exposed(), exposed, "{text}");
        }
    }

    #[test]
    fn every_server_of_an_address_is_asked_for_itself() {
        let address = read(
            "postgresql://u:p%40@a,b:7000,c/d?sslmode=disable&target_session_attrs=read-write\
             &application_name=x&options=-cwork_mem%3D1MB",
        );
        let servers = address.servers();
        let ports: Vec<_> = servers.iter().map(|one| one.get_ports()[0]).collect();
        assert_eq!(ports, [5432, 7000, 5432]);
        for (one, name) in servers.iter().zip(["a", "b", "c"]) {
            assert_eq!(one.get_hosts(), [Host::Tcp(name.into())]);
            assert_eq!(one.get_user(), Some("u"));
            assert_eq!(one.get_password(), Some(&b"p@"[..]));
            assert_eq!(one.get_dbname(), Some("d"));
            assert_eq!(one.get_application_name(), Some("x"));
            assert_eq!(one.get_options(), Some("-cwork_mem=1MB"));
        }
        let shared = read("host=a,b hostaddr=10.0.0.1,10.0.0.2 port=6000 user=u");
        for (one, ip) in shared.servers().iter().zip(["10.0.0.1", "10.0.0.2"]) {
            assert_eq!(
                one.get_hostaddrs(),
                [ip.parse::<std::net::IpAddr>().unwrap()]
            );
            assert_eq!(one.get_ports(), [6000]);
        }
        assert_eq!(read("postgresql://u@a/d").servers().len(), 1);
    }

    #[test]
    fn encrypted_means_verified() {
        for (text, authority) in [
            (
                "postgresql://db.example/d?sslmode=require",
                Authority::Public,
            ),
            (
                "postgresql://db.example/d?sslmode=verify-full&sslrootcert=system",
                Authority::Public,
            ),
            (
                "postgresql://db.example/d?application_name=x&sslrootcert=%2Fetc%2Fca+1.crt",
                Authority::File("/etc/ca+1.crt".into()),
            ),
            (
                "host=db.example sslrootcert = '/etc/my \\'own\\' ca.crt' sslmode=verify-full user=u",
                Authority::File("/etc/my 'own' ca.crt".into()),
            ),
        ] {
            let address = read(text);
            assert_eq!(
                address.protection,
                Protection::Verified(authority),
                "{text}"
            );
            assert_eq!(address.config.get_hosts().len(), 1);
        }
        let named = read("postgresql://u@db.example/d?application_name=x&sslmode=require");
        assert_eq!(named.config.get_application_name(), Some("x"));
        for wrong in [
            // The name in the certificate is not checked, so anybody with a certificate would do.
            "postgresql://db.example/d?sslmode=verify-ca",
            "postgresql://db.example/d?sslmode=on",
            "postgresql://db.example/d?sslmode=disable&sslrootcert=/ca",
            "postgresql://db.example/d?sslmode=disable&sslmode=require",
            "host=/var/run/postgresql sslmode=require",
            "user=u dbname=d",
            "nonsense",
        ] {
            let refusal = Address::parse(wrong).err();
            assert_eq!(refusal.as_deref(), Some("invalid_database"), "{wrong}");
        }
        let gone = read("postgresql://db.example/d?sslrootcert=/nowhere/ca.crt");
        assert_eq!(gone.tls().unwrap_err(), "database_authority");
    }
}
