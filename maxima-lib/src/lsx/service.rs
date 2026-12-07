use tokio::net::TcpListener;

use log::{info, warn};

use crate::lsx::connection::LSXConnectionError;
use crate::{core::LockedMaxima, lsx::connection::Connection};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc::Receiver;

#[derive(Error, Debug)]
pub enum LSXServerError {
    #[error(transparent)]
    Conn(#[from] LSXConnectionError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),
}

pub async fn start_server(port: u16, maxima: LockedMaxima) -> Result<(), LSXServerError> {
    let addr = format!("127.0.0.1:{}", port);

    let listener = TcpListener::bind(&addr).await?;
    info!("Listening on: {}", addr);

    loop {
        let (socket, addr) = match listener.accept().await {
            Ok(s) => s,
            Err(err) => return Err(LSXServerError::Io(err)),
        };

        info!("New LSX connection: {:?}", addr);
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let (mut conn, writer) = match Connection::new(maxima.clone(), socket, tx).await {
            Ok(connection) => connection,
            Err(err) => {
                warn!("Failed to establish LSX connection: {}", err);
                continue;
            }
        };

        conn.queue_challenge().await?;

        let mut maxima = maxima.lock().await;
        maxima.inc_connected_lsx();
        maxima.set_player_started();
        drop(maxima);

        tokio::spawn(async move {
            if let Err(err) = handle_client(conn, rx, writer).await {
                warn!("LSX connection error: {}", err);
            }
        });
    }
}

pub async fn handle_client(
    mut conn: Connection,
    mut rx: Receiver<String>,
    mut writer: OwnedWriteHalf,
) -> Result<(), LSXServerError> {
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            writer.write_all(msg.as_bytes()).await?;
        }
        Ok::<(), std::io::Error>(())
    });

    let result = loop {
        match conn.listen().await {
            Ok(_) => continue,
            Err(err) => break Err(LSXServerError::Conn(err)),
        }
    };

    drop(conn);
    match writer_task.await {
        Ok(Ok(())) => result,
        Ok(Err(err)) => Err(LSXServerError::Io(err)),
        Err(err) => Err(LSXServerError::Join(err)),
    }
}
