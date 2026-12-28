use super::*;

pub(super) async fn revisit(
    conn: &mut Conn,
    ip: IpAddr,
    logins: &Logins,
    visit: &mut Visit,
) -> Result<(ClientInformation, u32), ConnError> {
    conn.pending = logins.pending.slot(ip);
    if conn.pending.is_none() {
        let _ = tokio::time::timeout(
            DISCONNECT_TIMEOUT,
            conn.send(&play::Disconnect(&Text::translate(
                "multiplayer.disconnect.server_full",
                [],
            ))),
        )
        .await;
        return Err(ConnError::RateLimited);
    }
    // Input already in flight belongs to the old player. The acknowledgement
    // is the last play frame, even if the next phase shares a TCP read.
    let acknowledged = within(Instant::now() + logins.configuration, async {
        conn.send(&StartConfiguration).await?;
        let mut budget = MAX_UNCOMPRESSED_LEN;
        for _ in 0..256 {
            let frame = conn.read_frame().await?;
            budget = budget
                .checked_sub(frame.body_len())
                .ok_or(ConnError::RateLimited)?;
            let body = frame.decode()?;
            let mut r = glowberry_protocol::Reader::new(&body);
            use glowberry_data::packets::play::serverbound as input;
            let packet = r.varint()?;
            if packet == input::RESOURCE_PACK
                && let play::Serverbound::ResourcePack(PackAnswer { id, status: 1 }) =
                    play::Serverbound::decode(&body)?
                && visit.required_pack == Some(id)
            {
                return Err(ConnError::Kicked(PACK_DECLINED));
            }
            if packet == input::CONFIGURATION_ACKNOWLEDGED {
                return if r.remaining() == 0 {
                    Ok(())
                } else {
                    Err(ConnError::Kicked(PACKET_ERROR))
                };
            }
        }
        Err(ConnError::RateLimited)
    })
    .await;
    if let Err(error) = acknowledged {
        if let Some(reason) = error.reason() {
            let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, conn.send(&play::Disconnect(&reason)))
                .await;
        }
        return Err(error);
    }
    let result = async {
        let mut client = Configuring::new(conn, ip, logins);
        client.settings = visit.settings;
        client.stock = StockPack::Visit(visit.required_pack);
        within(client.deadline, client.sync_registries(logins)).await?;
        let mut updates = visit.requests.packets.take().unwrap_or_default();
        let last = updates.pop();
        for update in updates {
            client.conn.queue_encoded(&update);
        }
        if let Some(last) = last {
            if visit.requests.waiting() {
                client.requests = Some(&mut visit.requests);
                client.ask(&last, Step::Extensions, logins).await?;
                client.requests = None;
            } else {
                client.conn.queue_encoded(&last);
            }
        }
        within(client.deadline, async {
            client.conn.send(&config::FinishConfiguration).await?;
            client.wait(Step::Finish).await
        })
        .await?;
        Ok::<_, ConnError>((client.settings, client.tables))
    }
    .await;
    if let Err(error) = &result
        && let Some(reason) = error.reason()
    {
        let _ =
            tokio::time::timeout(DISCONNECT_TIMEOUT, conn.send(&config::Disconnect(&reason))).await;
    }
    conn.max_frame = MAX_FRAME_LEN;
    result
}
