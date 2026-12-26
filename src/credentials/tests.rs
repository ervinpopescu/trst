use super::*;

fn url(suffix: &str) -> String {
    format!("http://trst-creds-test-{suffix}.local:19091/rpc")
}

#[test]
fn save_completes_without_hanging() {
    assert_eq!(save(&url("save"), "user", "pass"), Ok(()));
}

#[test]
fn load_returns_none_for_unknown_url() {
    assert!(load(&url("load-miss")).is_none());
}

#[test]
fn delete_returns_ok_for_unknown_url() {
    let result = delete(&url("delete-miss"));
    assert!(result.is_ok());
}

#[test]
fn roundtrip_uses_the_test_keyring() {
    let u = url("roundtrip");
    assert_eq!(save(&u, "alice", "hunter2"), Ok(()));
    assert_eq!(load(&u), Some(("alice".to_string(), "hunter2".to_string())));
    assert_eq!(delete(&u), Ok(true));
    assert!(load(&u).is_none());
}
