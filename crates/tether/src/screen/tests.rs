use super::*;

#[test]
fn input_is_checked_and_clamped() {
    assert_eq!(
        sanitize_input(&json!({"type":"tap","x":1.5,"y":-2,"extra":"dropped"})),
        Some(json!({"type":"tap","x":1.0,"y":0.0}))
    );
    assert_eq!(
        sanitize_input(&json!({"type":"swipe","x1":0.1,"y1":0.2,"x2":0.3,"y2":0.4,"ms":99999})),
        Some(json!({"type":"swipe","x1":0.1,"y1":0.2,"x2":0.3,"y2":0.4,"ms":3000}))
    );
    assert_eq!(
        sanitize_input(&json!({"type":"key","key":"home"})),
        Some(json!({"type":"key","key":"home"}))
    );
    assert_eq!(sanitize_input(&json!({"type":"key","key":"power"})), None);
    assert_eq!(sanitize_input(&json!({"type":"tap","x":"1","y":0})), None);
    assert_eq!(sanitize_input(&json!({"type":"text","text":""})), None);
    assert_eq!(
        sanitize_input(&json!({"type":"text","text":"x".repeat(4097)})),
        None
    );
    assert_eq!(
        sanitize_input(&json!({"type":"launch","package":"a.b"})),
        None
    );
}

#[test]
fn window_follows_the_phone_shape() {
    assert_eq!(window_size(1080, 2340), (378, 872));
    assert_eq!(window_size(0, 0), (400, 872));
    // A tablet in landscape stays on screen.
    assert_eq!(window_size(2560, 1600), (1100, 872));
}

#[test]
fn base64_decodes_icons() {
    assert_eq!(decode_base64("iVBORw==").unwrap(), b"\x89PNG");
    assert_eq!(decode_base64("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
    assert!(decode_base64("not base64!").is_none());
}

#[test]
fn errors_say_what_to_do() {
    for e in [
        ConnectError::Unreachable,
        ConnectError::NotPaired,
        ConnectError::WrongPhone,
        ConnectError::BadProof,
    ] {
        for confirmed in [false, true] {
            let m = plain_error(&e, confirmed);
            assert!(m.ends_with('.'), "{m}");
            assert!(m.chars().next().is_some_and(char::is_uppercase), "{m}");
        }
    }
    assert!(plain_error(&ConnectError::NotPaired, false).contains("notification"));
}

#[tokio::test]
async fn cancelled_input_and_old_frames_do_not_cross_window_sessions() -> Result<()> {
    let (desktop, mut phone) = tokio::io::duplex(4096);
    let link = start_link(desktop, serde_json::from_value(json!({}))?, "phone".into());
    link.watch();
    let mut frames = link.frames();
    screen::write_json(&mut phone, &json!({"type":"state","state":"on"})).await?;
    screen::write_frame(&mut phone, KIND_FRAME, b"picture").await?;
    tokio::time::timeout(Duration::from_secs(2), frames.changed()).await??;
    assert!(link.shared_frame().is_some());

    // Cancel after submitting input but before the writer gets its turn. The next
    // window command must still get through without a late key press ahead of it.
    let key = json!({"type":"key","key":"home"});
    tokio::select! {
        biased;
        _ = link.agent_input(&key) => panic!("input completed before the writer ran"),
        _ = std::future::ready(()) => {}
    }
    link.unwatch();
    link.watch();
    assert!(link.shared_frame().is_none());
    tokio::time::timeout(Duration::from_secs(2), async {
        for on in [true, false, true] {
            loop {
                let message = screen::read_json(&mut phone).await?;
                if message["type"] == "ping" {
                    continue;
                }
                assert_eq!(message["type"], "stream");
                assert_eq!(message["on"], on);
                break;
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?
}
