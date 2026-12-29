use super::*;

/// The lines the pinned CLI prints under a pipe, with a verdict per code.
const CLI: &str = r#"
printf 'Opening browser to sign in…\n'
printf "If the browser didn't open, visit:\nhttps://claude.ai/oauth/authorize?code=true&state=fixture\nPaste code here if prompted > "
read -r code
[ "$code" = "good#code" ] || { echo "Couldn't log in: That code wasn't accepted." >&2; exit 1; }
printf '{"claudeAiOauth":{"accessToken":"sk-ant-oat01-fixture"}}' > "$1/.credentials.json"
printf 'Login successful.\n\ndevdesk.claude.login.v1\n'
printf '{\n  "loggedIn": true,\n  "email": "%s",\n  "orgId": "org",\n  "subscriptionType": "max"\n}\n' "$2"
"#;

fn login(auth: &ClaudeAuthentication, email: &str) -> Login {
    let staging = tempfile::tempdir_in(auth.root.join(LOGINS)).unwrap();
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", CLI, "cli"])
        .arg(staging.path())
        .arg(email);
    Login::begin(command, staging, None, Duration::from_secs(10)).unwrap()
}

fn opened(email: &str) -> (tempfile::TempDir, ClaudeAuthentication, String) {
    let root = tempfile::tempdir().unwrap();
    let auth = ClaudeAuthentication::new(root.path()).unwrap();
    let login = login(&auth, email);
    let id = login.id.clone();
    *auth.login.lock().unwrap() = Some(login);
    (root, auth, id)
}

#[test]
fn a_login_is_recovered_completed_and_frozen_by_account() {
    let (root, auth, login_id) = opened("first@example.test");
    let status = auth.status().unwrap();
    assert_eq!(status["authenticated"], false);
    assert_eq!(status["pending_login"]["loginId"], login_id);
    assert_eq!(
        auth.credential_reference().unwrap_err().code,
        "authentication_required"
    );
    // A second click or a reloaded page gets the login that is already waiting.
    assert_eq!(auth.start("unused").unwrap(), status["pending_login"]);

    let done = auth.submit(&login_id, " good#code\n").unwrap();
    assert_eq!(done["authenticated"], true);
    assert_eq!(done["account"]["subscription_type"], "max");
    let first = auth.credential_reference().unwrap();
    let directory = account_directory(&auth.root, &first).unwrap();
    assert!(directory.join(CREDENTIAL).is_file());

    let next = login(&auth, "second@example.test");
    let id = next.id.clone();
    *auth.login.lock().unwrap() = Some(next);
    auth.submit(&id, "good#code").unwrap();
    assert_ne!(auth.credential_reference().unwrap(), first);
    account_directory(&auth.root, &first).expect("a frozen session keeps its account");

    // Neither the code nor a token is in anything DevDesk writes itself.
    let registered = fs::read_to_string(root.path().join(ACCOUNTS).join(ACTIVE)).unwrap();
    assert!(!registered.contains("sk-ant") && !registered.contains("good#code"));
    // A restarted Host finds the same account.
    let reopened = ClaudeAuthentication::new(root.path()).unwrap();
    assert_eq!(
        reopened.credential_reference().unwrap(),
        auth.credential_reference().unwrap()
    );
}

#[test]
fn a_refused_code_reports_the_cli_and_requires_a_new_login() {
    let (_root, auth, login_id) = opened("first@example.test");
    assert_eq!(auth.submit("another", "x").unwrap_err().code, "not_found");
    assert!(auth.submit(&login_id, "two words").is_err());
    let refused = auth.submit(&login_id, "bad#code").unwrap_err();
    assert_eq!(refused.code, "authentication_failed");
    assert!(
        refused.message.contains("wasn't accepted"),
        "{}",
        refused.message
    );
    assert!(!refused.message.contains("bad#code"));
    let status = auth.status().unwrap();
    assert_eq!(
        (&status["authenticated"], &status["pending"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(
        auth.submit(&login_id, "good#code").unwrap_err().code,
        "not_found"
    );
}

#[test]
fn cancelling_stops_the_cli() {
    let (_root, auth, login_id) = opened("first@example.test");
    let pid = auth.login.lock().unwrap().as_ref().unwrap().child.id() as libc::pid_t;
    auth.cancel(&login_id).unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(auth.status().unwrap()["pending"], false);
}

#[test]
fn only_the_official_authorization_page_is_offered() {
    for (line, accepted) in [
        ("https://claude.ai/oauth/authorize?x=1", true),
        ("https://claude.com/cai/oauth/authorize?x=1", true),
        ("https://claude.ai.evil.test/oauth/authorize", false),
        ("http://claude.ai/oauth/authorize", false),
        ("https://claude.ai:8443/oauth/authorize", false),
        ("https://claude.ai/login", false),
        ("If the browser didn't open, visit:", false),
    ] {
        assert_eq!(authorization_url(line).is_some(), accepted, "{line}");
    }
}

#[test]
fn the_installed_models_are_listed_once_with_their_efforts() {
    let found = json!({"models":[
        {"value":"default","resolvedModel":"claude-opus-5-6","supportedEffortLevels":["low","high"]},
        {"value":"opus","resolvedModel":"claude-opus-5-6","supportedEffortLevels":["low","high"]},
        {"value":"claude-haiku","supportsEffort":false}]});
    let models = listed(&found);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["model"], "claude-opus-5-6");
    assert_eq!(
        models[0]["supportedReasoningEfforts"][1]["reasoningEffort"],
        "high"
    );
    assert_eq!(models[1]["supportedReasoningEfforts"], json!([]));
}
