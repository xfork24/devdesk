//! A large file goes in parts, so that a line that breaks costs one part and not everything.
use super::{Fault, Objects, Request};

/// The text of the first element with this name. S3 answers with small, flat documents.
pub(super) fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    rest.split_once(&format!("</{name}>")).map(|(text, _)| text)
}

/// Everything but what may stand for itself in a query.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Objects {
    /// The caller reads the result, so an answer that lies is found there.
    pub(super) fn in_parts(&self, address: &str, data: &[u8], size: usize) -> Result<(), Fault> {
        let begin = Request {
            query: "?uploads=".into(),
            ..Request::new("POST")
        };
        let answer = self.call(address, &begin)?;
        let text = String::from_utf8_lossy(&answer.body);
        let upload = encoded(element(&text, "UploadId").ok_or(Fault::Away)?);
        let done = self.send_parts(address, data, size, &upload);
        if done.is_err() {
            // What stays behind if this fails too is removed by a rule of the bucket.
            let end = Request {
                query: format!("?uploadId={upload}"),
                ..Request::new("DELETE")
            };
            let _ = self.call(address, &end);
        }
        done
    }

    fn send_parts(
        &self,
        address: &str,
        data: &[u8],
        size: usize,
        upload: &str,
    ) -> Result<(), Fault> {
        let mut list = String::from("<CompleteMultipartUpload>");
        for (n, bytes) in data.chunks(size).enumerate() {
            let number = n + 1;
            let part = Request {
                query: format!("?partNumber={number}&uploadId={upload}"),
                body: Some(bytes),
                ..Request::new("PUT")
            };
            let answer = self
                .call(address, &part)
                .or_else(|_| self.call(address, &part))?;
            let etag = answer.etag.ok_or(Fault::Away)?;
            let etag = etag.replace('&', "&amp;").replace('<', "&lt;");
            list += &format!("<Part><PartNumber>{number}</PartNumber><ETag>{etag}</ETag></Part>");
        }
        list += "</CompleteMultipartUpload>";
        let end = Request {
            query: format!("?uploadId={upload}"),
            body: Some(list.as_bytes()),
            ..Request::new("POST")
        };
        self.call(address, &end).map(drop)
    }
}
