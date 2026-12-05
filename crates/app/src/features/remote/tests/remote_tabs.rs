//! Another machine's sessions as tabs. This app hosts agent tabs whose
//! backend is the relay tests' stand-in, and is paired with itself: the
//! machine its remote tabs follow is its own host, over 127.0.0.1.

use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use pi_rpc::UiAnswer;
use serde_json::json;

use super::super::{MachineState, SessionRef, add_machine, get, new_pairing, set};
use super::relay::{agent, close, dismiss_in_window, hosting, id, read, window_request};
use super::{Scratch, on, shown_link};
use crate::features::session::SessionView;

/// Run the app until `done` holds, while the network's threads work.
fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(cx) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The sessions this app lists for itself as a machine.
fn listed(cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.update(|_, cx| {
        let machines = get(cx).unwrap().machines();
        machines
            .first()
            .map(|m| {
                m.sessions
                    .iter()
                    .map(|info| (info.id.clone(), info.title.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Pair this app with its own host; the machine's key.
fn pair_with_itself(cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| new_pairing(cx));
    let link = shown_link(cx);
    cx.update(|_, cx| add_machine(&link, "laptop", cx));
    until(cx, "the machine to connect", |cx| !listed(cx).is_empty());
    cx.update(|_, cx| get(cx).unwrap().machines()[0].saved.fingerprint.clone())
}

/// A tab following the host tab `view` through the machine `machine`.
fn remote_tab(
    scratch: &Scratch,
    machine: &str,
    view: &Entity<SessionView>,
    cx: &mut VisualTestContext,
) -> Entity<SessionView> {
    let at = SessionRef {
        machine: machine.to_string(),
        machine_name: "studio".into(),
        session: id(view),
        title: "agent".into(),
    };
    let dir = scratch.0.clone();
    cx.update(|window, cx| {
        cx.new(|cx| {
            let mut tab = SessionView::new_remote(dir, at, window, cx);
            tab.ensure_started(window, cx);
            tab
        })
    })
}

fn named(tab: &Entity<SessionView>, cx: &mut VisualTestContext) -> Option<String> {
    tab.read_with(cx, |tab, _| tab.named_title())
}

fn attachments(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| get(cx).unwrap().relay.attachments())
}

#[gpui_kit::test]
fn a_machines_session_list_follows_its_host(cx: &mut TestAppContext) {
    let scratch = Scratch::new("tabs-list");
    let (view, cx) = hosting(&scratch, cx);
    pair_with_itself(cx);
    let first = (id(&view), "agent".to_string());
    assert_eq!(listed(cx), std::slice::from_ref(&first));

    let second = agent(&scratch, "second", cx);
    let both = vec![first.clone(), (id(&second), "second".to_string())];
    until(cx, "the second session", |cx| listed(cx) == both);
    window_request(&view, json!({"type": "name", "tag": "Renamed"}), cx);
    until(cx, "the new title", |cx| listed(cx)[0].1 == "Renamed");
    close(second, cx);
    until(cx, "the closed session to go", |cx| listed(cx).len() == 1);
}

#[gpui_kit::test]
fn opening_a_session_shows_its_snapshot_then_its_events(cx: &mut TestAppContext) {
    let scratch = Scratch::new("tabs-open");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    assert_eq!(tab.read_with(cx, |tab, _| tab.title()), "agent · studio");

    // The stand-in's conversation is one prompt, "hello".
    until(cx, "the snapshot", |cx| {
        named(&tab, cx).as_deref() == Some("hello")
    });
    window_request(&view, json!({"type": "name", "tag": "Renamed"}), cx);
    until(cx, "the event", |cx| {
        named(&tab, cx).as_deref() == Some("Renamed")
    });
}

#[gpui_kit::test]
fn a_prompt_from_a_remote_tab_reaches_the_host_and_its_answer_comes_back(cx: &mut TestAppContext) {
    let scratch = Scratch::new("tabs-prompt");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    until(cx, "the snapshot", |cx| named(&tab, cx).is_some());

    let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
    tab.update(cx, |tab, cx| {
        let answer = answer.clone();
        tab.run_extension_command("handled".into(), cx, move |result, _| {
            *answer.borrow_mut() = Some(result);
        });
    });
    until(cx, "the answer", |_| answer.borrow().is_some());
    assert_eq!(answer.borrow_mut().take(), Some(Ok(())));
    let prompts = read(&scratch, "agent", "prompt");
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert_eq!(prompts[0]["message"], "handled");
}

#[gpui_kit::test]
fn a_question_answered_in_a_remote_tab_is_resolved_on_the_host_and_in_the_tab(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("tabs-answer");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    until(cx, "the snapshot", |cx| named(&tab, cx).is_some());
    let needs_you = |tab: &Entity<SessionView>, cx: &mut VisualTestContext| {
        tab.read_with(cx, |tab, _| tab.needs_you())
    };

    window_request(&view, json!({"type": "ask", "tag": "q1"}), cx);
    until(cx, "the question", |cx| needs_you(&tab, cx));
    tab.update_in(cx, |tab, window, cx| {
        tab.answer_remote("q1", UiAnswer::Confirmed(true), window, cx)
    })
    .unwrap();
    until(cx, "the host to resolve it", |cx| !needs_you(&view, cx));
    assert!(!needs_you(&tab, cx));
    // The stand-in logs what it reads on its own time.
    until(cx, "the answer to reach the agent", |_| {
        !read(&scratch, "agent", "extension_ui_response").is_empty()
    });
    assert_eq!(
        read(&scratch, "agent", "extension_ui_response"),
        [json!({"type": "extension_ui_response", "id": "q1", "confirmed": true})]
    );

    // Answered in the host's window: the tab's copy goes.
    window_request(&view, json!({"type": "ask", "tag": "q2"}), cx);
    until(cx, "the second question", |cx| needs_you(&tab, cx));
    dismiss_in_window(&view, cx);
    until(cx, "the tab to drop it", |cx| !needs_you(&tab, cx));
}

#[gpui_kit::test]
fn closing_a_remote_tab_detaches_it(cx: &mut TestAppContext) {
    let scratch = Scratch::new("tabs-close");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    until(cx, "the attachment", |cx| attachments(cx) == 1);
    close(tab, cx);
    until(cx, "the detach", |cx| attachments(cx) == 0);
}

#[gpui_kit::test]
fn a_lost_connection_shows_reconnecting_and_reattaches_with_a_fresh_snapshot(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("tabs-reconnect");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    until(cx, "the snapshot", |cx| {
        named(&tab, cx).as_deref() == Some("hello")
    });
    window_request(&view, json!({"type": "name", "tag": "Renamed"}), cx);
    until(cx, "the event", |cx| {
        named(&tab, cx).as_deref() == Some("Renamed")
    });
    let snapshots = read(&scratch, "agent", "get_messages").len();

    let port = cx.update(|_, cx| get(cx).unwrap().setting().port);
    let off = gentle_core::remote_host::RemoteHost {
        enabled: false,
        ..on(port)
    };
    cx.update(|_, cx| set(off, cx));
    let reconnecting = |tab: &Entity<SessionView>, cx: &mut VisualTestContext| {
        tab.read_with(cx, |tab, _| tab.reconnecting())
    };
    until(cx, "reconnecting", |cx| reconnecting(&tab, cx));
    assert!(cx.update(|_, cx| { get(cx).unwrap().machines()[0].state != MachineState::Connected }));

    cx.update(|_, cx| set(on(port), cx));
    until(cx, "the reattach", |cx| !reconnecting(&tab, cx));
    // A fresh snapshot: the conversation as the host has it, without the
    // name the event gave before.
    assert_eq!(named(&tab, cx).as_deref(), Some("hello"));
    assert_eq!(read(&scratch, "agent", "get_messages").len(), snapshots + 1);
}

#[gpui_kit::test]
fn a_remote_tab_is_never_listed_by_this_apps_host(cx: &mut TestAppContext) {
    let scratch = Scratch::new("tabs-loop");
    let (view, cx) = hosting(&scratch, cx);
    let machine = pair_with_itself(cx);
    let tab = remote_tab(&scratch, &machine, &view, cx);
    until(cx, "the snapshot", |cx| named(&tab, cx).is_some());
    // A local tab opened after it is listed, the remote one never.
    let second = agent(&scratch, "second", cx);
    until(cx, "the second session", |cx| listed(cx).len() == 2);
    let ids: Vec<String> = listed(cx).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [id(&view), id(&second)]);
}
