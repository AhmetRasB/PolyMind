//! The role of a chat whose folder is reached through a link, on every system (S2-275, S2-289, S2-305): the link tests of
//! `chat_rules.rs` and `roles_runs.rs` run only on Unix. Windows lets a program make a link in developer mode or as an
//! administrator (as on the CI machines); without that these tests say so and check nothing.

mod t19b_common;

use std::path::{Path, PathBuf};

use pm_types::AutoApprove;
use serde_json::json;
use t19b_common::*;

fn unlink(link: &Path) {
    // (on Windows a link to a folder is removed like a folder)
    let _ = if cfg!(windows) { std::fs::remove_dir(link) } else { std::fs::remove_file(link) };
}

/// Points `link` to `to`. False when this account may not make links.
fn point(link: &Path, to: &Path) -> bool {
    unlink(link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(to, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(to, link);
    match made {
        Ok(()) => true,
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(1314) => {
            eprintln!("skipped: this account may not make links");
            false
        }
        Err(e) => panic!("{e}"),
    }
}

async fn register(c: &mut Client, path: &Path) -> String {
    c.request("projects.register", json!({ "path": path })).await["id"].as_str().unwrap().to_string()
}

async fn assign(c: &mut Client, role: &str, project: &str) {
    c.request("polymind.roles.assign", json!({ "roleId": role, "kind": "project", "target": project })).await;
}

async fn yolo(c: &mut Client) {
    c.request("polymind.autoApprove.set", json!({ "scope": "global", "acknowledgeYolo": true, "patch": { "yolo": true } })).await;
}

/// A change of roles that has nothing to do with the chat: every chat is looked at again.
async fn unrelated_change(c: &mut Client, other: &str) {
    assign(c, "coder", other).await;
    c.request("polymind.roles.unassign", json!({ "kind": "project", "target": other })).await;
}

/// The link of a chat goes from every place to every other one: a project that may only read, one that may edit, no project,
/// and nowhere. A run has the role of the place it runs in; while the link is missing the last role stays.
#[tokio::test]
async fn a_chat_has_the_role_of_the_place_its_link_points_to() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let (a, b, other, link) = (h.folder("a"), h.folder("b"), h.folder("other"), h.folder("links").join("l"));
    let free = tempfile::tempdir().unwrap();
    if !point(&link, &b) {
        return;
    }
    yolo(&mut c).await;
    let (ia, ib, io) = (register(&mut c, &a).await, register(&mut c, &b).await, register(&mut c, &other).await);
    assign(&mut c, "read-only", &ia).await;
    assign(&mut c, "coder", &ib).await;
    let (key, id) = c.chat(json!({ "cwd": link })).await;
    let coder = h.rules(&id).await.unwrap();
    assert!(coder.edit_project && !coder.yolo);

    let places: [(Option<&Path>, AutoApprove); 4] = [(Some(&a), AutoApprove::default()), (Some(&b), coder), (Some(free.path()), AutoApprove::default()), (None, AutoApprove::default())];
    for from in 0..places.len() {
        for to in 0..places.len() {
            let mut want = None;
            for n in [from, to] {
                let (place, rules) = &places[n];
                match place {
                    Some(p) => {
                        assert!(point(&link, p));
                        assert!(c.asks_and(&key, WIPE, "deny").await, "{from} {to}: YOLO never counts here");
                        want = Some(rules.clone());
                    }
                    None => {
                        unlink(&link);
                        unrelated_change(&mut c, &io).await;
                    }
                }
                let now = h.rules(&id).await;
                assert!(want.is_none() || now == want, "{from} {to}: {now:?}, not {want:?}");
                assert!(!now.unwrap().yolo, "{from} {to}");
            }
        }
    }
    h.server.stop().await;
}

/// The closer role goes while the link is missing: the outer one counts, also when the link is back.
#[tokio::test]
async fn the_outer_role_counts_when_the_closer_one_goes_while_the_link_is_missing() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let (outer, inner, link) = (h.folder("o"), h.folder("o/in"), h.folder("links").join("l"));
    if !point(&link, &inner) {
        return;
    }
    yolo(&mut c).await;
    let (io, ii) = (register(&mut c, &outer).await, register(&mut c, &inner).await);
    assign(&mut c, "read-only", &io).await;
    assign(&mut c, "full", &ii).await;
    let (key, id) = c.chat(json!({ "cwd": link })).await;
    assert!(h.rules(&id).await.unwrap().edit_all);
    unlink(&link);
    c.request("polymind.roles.unassign", json!({ "kind": "project", "target": ii })).await;
    assert_eq!(h.rules(&id).await, Some(AutoApprove::default()));
    assert!(point(&link, &inner));
    assert!(c.asks_and(&key, WIPE, "deny").await);
    assert_eq!(h.rules(&id).await, Some(AutoApprove::default()));
    h.server.stop().await;
}

/// A project folder becomes a link to another project: the stricter role counts, whichever of the two is strict.
#[tokio::test]
async fn of_two_projects_that_are_one_folder_the_stricter_role_counts() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    yolo(&mut c).await;
    for (n, roles) in [["full", "read-only"], ["read-only", "full"]].into_iter().enumerate() {
        let folders: Vec<PathBuf> = ["a", "b"].iter().map(|f| h.folder(&format!("{n}/{f}"))).collect();
        for (folder, role) in folders.iter().zip(roles) {
            let id = register(&mut c, folder).await;
            assign(&mut c, role, &id).await;
        }
        let (key, id) = c.chat(json!({ "cwd": folders[1] })).await;
        std::fs::remove_dir(&folders[0]).unwrap();
        if !point(&folders[0], &folders[1]) {
            return;
        }
        assert!(c.asks_and(&key, WIPE, "deny").await, "{roles:?}");
        assert_eq!(h.rules(&id).await, Some(AutoApprove::default()), "{roles:?}");
        let (_, id) = c.chat(json!({ "cwd": folders[0] })).await;
        assert_eq!(h.rules(&id).await, Some(AutoApprove::default()), "a new chat, {roles:?}");
    }
    h.server.stop().await;
}

/// A chat made by a background run while its folder is not there gets the role before it runs anything in it.
#[tokio::test]
async fn a_chat_made_while_its_folder_was_missing_gets_its_role_before_it_runs() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    yolo(&mut c).await;
    let (project, link) = (h.folder("o"), h.folder("links").join("l"));
    let id = register(&mut c, &project).await;
    assign(&mut c, "read-only", &id).await;
    let (made, _) = h.engine.run_headless("go", None, None, Some(link.clone()), None).await.unwrap();
    assert_eq!(h.rules(&made).await, None, "nobody can tell where it is");
    if !point(&link, &project) {
        return;
    }
    let found = c.request("sessions.resolve", json!({ "sessionId": made })).await;
    let key = found["key"].as_str().unwrap_or_else(|| panic!("{found}")).to_string();
    assert!(c.asks_and(&key, WIPE, "deny").await);
    assert_eq!(h.rules(&made).await, Some(AutoApprove::default()));
    h.server.stop().await;
}
