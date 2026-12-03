//! The history kept between launches: restored at start, `encryptHistory`
//! pages only in an encrypted storage, `clearHistory` and logout wiping it.

mod support;

use std::io;
use std::sync::{Arc, Mutex};

use futures::executor::block_on;
use inertia_gpui::transport::{EncryptedFile, Storage};
use inertia_gpui::{Client, ClientConfig, VisitOptions};
use serde_json::{Value, json};
use support::*;

/// A storage in memory, shared by clones (one "disk" across launches).
#[derive(Clone, Default)]
struct Memory {
    data: Arc<Mutex<Option<Vec<u8>>>>,
    encrypted: bool,
}

impl Memory {
    fn encrypted() -> Self {
        Self {
            encrypted: true,
            ..Self::default()
        }
    }

    fn contents(&self) -> String {
        String::from_utf8(self.data.lock().unwrap().clone().unwrap_or_default()).unwrap()
    }
}

impl Storage for Memory {
    fn load(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.data.lock().unwrap().clone())
    }

    fn save(&self, data: &[u8]) -> io::Result<()> {
        *self.data.lock().unwrap() = Some(data.to_vec());
        Ok(())
    }

    fn is_encrypted(&self) -> bool {
        self.encrypted
    }
}

fn client(mock: &Mock) -> Client {
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());
    Client::new(config, mock.clone())
}

fn a_page(url: &str, extra: Value) -> Value {
    let mut page = json!({
        "component": "Page",
        "props": { "errors": {}, "url": url },
        "url": url,
        "version": "1",
    });
    page.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    page
}

fn visit(client: &Client, mock: &Mock, url: &str, extra: Value) {
    mock.reply(page(a_page(url, extra)));
    block_on(client.visit(url, VisitOptions::get())).unwrap();
}

fn urls(client: &Client) -> Vec<String> {
    client
        .history()
        .entries()
        .iter()
        .map(|entry| entry.page.url.clone())
        .collect()
}

#[test]
fn the_history_survives_a_restart() {
    let disk = Memory::default();
    let mock = Mock::new();
    let first = client(&mock);
    assert!(first.persist_history(disk.clone()).unwrap().is_none());
    visit(&first, &mock, "/a", json!({}));
    visit(&first, &mock, "/b", json!({}));
    first.remember("scroll", json!(120));
    first.back().unwrap();

    // Next launch: the current page comes back at once, without a request.
    let mock = Mock::new();
    let second = client(&mock);
    let restored = second.persist_history(disk.clone()).unwrap().unwrap();
    assert!(restored.component_changed);
    assert_eq!(restored.page.url, "/a");
    assert_eq!(second.page().unwrap().url, "/a");
    assert_eq!(urls(&second), ["/a", "/b"]);
    assert_eq!(mock.request_count(), 0);

    // Forward works, with the remembered state.
    assert_eq!(second.forward().unwrap().page.url, "/b");
    assert_eq!(second.remembered("scroll"), Some(json!(120)));
}

#[test]
fn encrypted_pages_never_reach_a_plain_storage() {
    let disk = Memory::default();
    let mock = Mock::new();
    let client = client(&mock);
    client.persist_history(disk.clone()).unwrap();
    visit(&client, &mock, "/public", json!({}));
    visit(
        &client,
        &mock,
        "/account",
        json!({ "encryptHistory": true, "props": { "errors": {}, "iban": "FR76 secret" } }),
    );

    // In memory the page is there; on disk it isn't.
    assert_eq!(urls(&client), ["/public", "/account"]);
    assert!(!disk.contents().contains("secret"));
    assert!(!disk.contents().contains("/account"));

    // Restored, the closest earlier page is current.
    let restored = self::client(&Mock::new())
        .persist_history(disk)
        .unwrap()
        .unwrap();
    assert_eq!(restored.page.url, "/public");
}

#[test]
fn an_encrypted_storage_keeps_them() {
    let disk = Memory::encrypted();
    let mock = Mock::new();
    let client = client(&mock);
    client.persist_history(disk.clone()).unwrap();
    visit(
        &client,
        &mock,
        "/account",
        json!({ "encryptHistory": true }),
    );

    let restored = self::client(&Mock::new())
        .persist_history(disk)
        .unwrap()
        .unwrap();
    assert_eq!(restored.page.url, "/account");
    assert!(restored.page.encrypt_history);
}

#[test]
fn a_plain_storage_with_encrypted_pages_is_not_trusted() {
    // Written by an encrypted storage, read back through a plain one.
    let encrypted = Memory::encrypted();
    let mock = Mock::new();
    let client = client(&mock);
    client.persist_history(encrypted.clone()).unwrap();
    visit(&client, &mock, "/public", json!({}));
    visit(
        &client,
        &mock,
        "/account",
        json!({ "encryptHistory": true }),
    );

    let plain = Memory {
        encrypted: false,
        ..encrypted
    };
    let restored = self::client(&Mock::new())
        .persist_history(plain)
        .unwrap()
        .unwrap();
    assert_eq!(restored.page.url, "/public");
}

#[test]
fn clear_history_and_logout_wipe_the_storage() {
    let disk = Memory::default();
    let mock = Mock::new();
    let client = client(&mock);
    client.persist_history(disk.clone()).unwrap();
    visit(&client, &mock, "/a", json!({}));
    visit(&client, &mock, "/b", json!({}));
    visit(&client, &mock, "/login", json!({ "clearHistory": true }));
    assert!(!disk.contents().contains("/a"));
    assert!(disk.contents().contains("/login"));

    client.clear_session();
    let restored = self::client(&Mock::new()).persist_history(disk).unwrap();
    assert!(restored.is_none());
}

#[test]
fn a_page_already_shown_wins_over_the_saved_one() {
    let disk = Memory::default();
    let mock = Mock::new();
    let earlier = client(&mock);
    earlier.persist_history(disk.clone()).unwrap();
    visit(&earlier, &mock, "/old", json!({}));

    let client = client(&mock);
    visit(&client, &mock, "/new", json!({}));
    assert!(client.persist_history(disk.clone()).unwrap().is_none());
    assert_eq!(urls(&client), ["/new"]);
    assert!(disk.contents().contains("/new"));
    assert!(!disk.contents().contains("/old"));
}

#[test]
fn a_damaged_or_foreign_history_is_an_error_and_gets_replaced() {
    let disk = Memory::default();
    disk.save(b"{\"version\":99,\"history\":{}}").unwrap();
    let mock = Mock::new();
    let client = client(&mock);
    assert_eq!(
        client.persist_history(disk.clone()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(client.page().is_none());

    visit(&client, &mock, "/a", json!({}));
    assert!(disk.contents().contains("/a"));

    // Only once per client.
    assert_eq!(
        client
            .persist_history(Memory::default())
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn works_with_an_encrypted_file() {
    let directory =
        std::env::temp_dir().join(format!("inertia-gpui-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let path = directory.join("history.bin");
    let key = EncryptedFile::generate_key();

    let mock = Mock::new();
    let client = client(&mock);
    client
        .persist_history(EncryptedFile::new(&path, key))
        .unwrap();
    visit(
        &client,
        &mock,
        "/account",
        json!({ "encryptHistory": true, "props": { "errors": {}, "iban": "FR76 secret" } }),
    );
    let file = std::fs::read(&path).unwrap();
    assert!(!file.windows(6).any(|window| window == b"secret"));

    let restored = self::client(&Mock::new())
        .persist_history(EncryptedFile::new(&path, key))
        .unwrap()
        .unwrap();
    assert_eq!(restored.page.props["iban"], json!("FR76 secret"));
    let _ = std::fs::remove_dir_all(&directory);
}
