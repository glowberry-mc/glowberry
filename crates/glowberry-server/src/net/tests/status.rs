//! What a server list is told, over a socket.
use super::*;
use tokio::io::AsyncReadExt;

async fn listed(shared: Shared) -> serde_json::Value {
    let (mut client, server) = start(shared, Logins::default()).await;
    client.send(handshake_ids::INTENTION, |out| {
        out.put_varint(PROTOCOL_VERSION);
        out.put_string("localhost");
        out.put_u16(25565);
        out.put_varint(1);
    });
    client.send(0, |_| {});
    client.send(1, |out| out.put_i64(7));
    client.flush().await;
    let (_, payload) = client.recv().await;
    let status = Reader::new(&payload).string(32_767).unwrap().to_owned();
    let (id, payload) = client.recv().await;
    assert_eq!((id, &payload[..]), (1, &7i64.to_be_bytes()[..]));
    assert!(server.await.unwrap().unwrap().is_none());
    serde_json::from_str(&status).unwrap()
}

/// What comes back for these bytes before the server closes.
async fn raw(shared: Shared, bytes: &[u8]) -> Vec<u8> {
    let (mut client, server) = start(shared, Logins::default()).await;
    client.conn.stream.write_all(bytes).await.unwrap();
    let mut reply = Vec::new();
    client.conn.stream.read_to_end(&mut reply).await.unwrap();
    assert!(server.await.unwrap().unwrap().is_none());
    reply
}

#[tokio::test]
async fn a_status_names_players_unless_they_or_the_server_hide_them() {
    let shared = || Shared {
        online: 2.into(),
        listed: vec![Some((NOTCH, "alice".into())), None].into(),
        icon: Some("data:image/png;base64,AAAA".into()),
        ..offline()
    };
    let status = listed(shared()).await;
    assert_eq!(status["players"]["online"], 2);
    assert_eq!(status["favicon"], "data:image/png;base64,AAAA");
    assert_eq!(status.get("enforcesSecureChat"), None);
    let sample = status["players"]["sample"].as_array().unwrap();
    assert_eq!(sample.len(), 2);
    for (name, id) in [("alice", NOTCH), ("Anonymous Player", Uuid::nil())] {
        assert!(sample.contains(&serde_json::json!({ "name": name, "id": id.to_string() })));
    }

    let hidden = shared();
    hidden.config.hide_online_players.set(true);
    let status = listed(hidden).await;
    assert_eq!(status["players"]["online"], 2);
    assert_eq!(status["players"].get("sample"), None);
}

#[tokio::test]
async fn a_crowd_is_sampled() {
    let shared = Shared {
        listed: vec![None; 100].into(),
        ..offline()
    };
    let status = listed(shared).await;
    assert_eq!(status["players"]["sample"].as_array().unwrap().len(), 12);
}

#[tokio::test]
async fn old_pings_get_the_reply_their_clients_read() {
    let shared = || {
        let shared = offline();
        shared.config.motd.set("caf\u{e9}".into());
        shared
    };
    let text = |reply: Vec<u8>| {
        assert_eq!(reply[0], 0xFF);
        let units: Vec<u16> = reply[3..]
            .chunks(2)
            .map(|unit| u16::from_be_bytes([unit[0], unit[1]]))
            .collect();
        assert_eq!(
            usize::from(u16::from_be_bytes([reply[1], reply[2]])),
            units.len()
        );
        String::from_utf16(&units).unwrap()
    };
    assert_eq!(
        text(raw(shared(), &[0xFE]).await),
        "caf\u{e9}\u{a7}0\u{a7}20"
    );
    let detailed = format!("\u{a7}1\x00127\0{VERSION_NAME}\0caf\u{e9}\x000\x0020");
    assert_eq!(text(raw(shared(), &[0xFE, 1]).await), detailed);
    assert_eq!(text(raw(shared(), &[0xFE, 1, 0xFA, 0]).await), detailed);
}

#[tokio::test]
async fn status_replies_can_be_turned_off() {
    let silent = || {
        let shared = offline();
        shared.config.status_replies.set(false);
        shared
    };
    // An old ping hears nothing for as long as it cares to wait.
    let (mut client, server) = start(silent(), Logins::default()).await;
    let stream = &mut client.conn.stream;
    stream.write_all(&[0xFE, 1]).await.unwrap();
    stream.shutdown().await.unwrap();
    assert_eq!(stream.read_to_end(&mut Vec::new()).await.unwrap(), 0);
    assert!(server.await.unwrap().is_err());
    let mut handshake = BytesMut::new();
    handshake.put_varint(handshake_ids::INTENTION);
    handshake.put_varint(PROTOCOL_VERSION);
    handshake.put_string("localhost");
    handshake.put_u16(25565);
    handshake.put_varint(1);
    let mut frame = BytesMut::new();
    frame.put_varint(handshake.len() as i32);
    frame.extend_from_slice(&handshake);
    assert!(raw(silent(), &frame).await.is_empty());
}

#[test]
fn an_icon_has_to_be_a_png_of_the_right_size_that_fits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("icon.png");
    let png = |width: u32, height: u32, length: usize| {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png.resize(length, 0);
        std::fs::write(&path, png).unwrap();
        icon(dir.path())
    };
    assert_eq!(icon(dir.path()), None);
    let found = png(64, 64, 40).unwrap();
    assert!(found.starts_with("data:image/png;base64,iVBORw0KGgo"));
    assert_eq!(png(32, 32, 40), None);
    assert_eq!(png(64, 128, 40), None);
    assert!(png(64, 64, 16 * 1024).is_some());
    assert_eq!(png(64, 64, 32 * 1024), None);
    std::fs::write(&path, "hello").unwrap();
    assert_eq!(icon(dir.path()), None);
}
