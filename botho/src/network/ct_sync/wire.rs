//! Bounded libp2p request-response framing for candidate archival sync.
use super::*;
use bincode::Options;
use futures::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use libp2p::request_response::Codec;
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) enum Request {
    Headers { height: u64, hash: Hash, count: u16 },
    Block { height: u64, hash: Hash },
    Round { height: u64 },
    Pool { parent: Hash },
    Transfer { parent: Hash, id: Hash },
    NativePool { parent: Hash },
    NativeTransfer { parent: Hash, id: Hash },
    Certificate { height: u64, hash: Hash },
}
#[derive(Debug)]
pub(super) enum Reply {
    Unavailable,
    Busy,
    Data(Vec<u8>),
}

#[derive(Default, Clone)]
pub(super) struct BlockCodec;

async fn read_bounded(input: &mut (impl AsyncRead + Unpin), limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut bytes).await?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "candidate sync frame too large",
        ));
    }
    Ok(bytes)
}
impl Codec for BlockCodec {
    type Protocol = StreamProtocol;
    type Request = Request;
    type Response = Reply;
    async fn read_request<T: AsyncRead + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
    ) -> io::Result<Request> {
        let raw = read_bounded(io, 4 + 2 * 32).await?;
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(&raw)
            .map_err(io::Error::other)
    }
    async fn write_request<T: AsyncWrite + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        request: Request,
    ) -> io::Result<()> {
        io.write_all(&bincode::serialize(&request).map_err(io::Error::other)?)
            .await
    }
    async fn read_response<T: AsyncRead + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
    ) -> io::Result<Reply> {
        let mut tag = [0];
        io.read_exact(&mut tag).await?;
        match tag[0] {
            0 | 1 if read_bounded(io, 0).await?.is_empty() => Ok(if tag[0] == 0 {
                Reply::Unavailable
            } else {
                Reply::Busy
            }),
            2 => Ok(Reply::Data(
                read_bounded(io, CandidateBlock::MAX_WIRE_BYTES).await?,
            )),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unknown candidate sync reply",
            )),
        }
    }
    async fn write_response<T: AsyncWrite + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        response: Reply,
    ) -> io::Result<()> {
        match response {
            Reply::Unavailable => io.write_all(&[0]).await,
            Reply::Busy => io.write_all(&[1]).await,
            Reply::Data(body) => {
                if body.len() > CandidateBlock::MAX_WIRE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "candidate sync frame too large",
                    ));
                }
                io.write_all(&[2]).await?;
                io.write_all(&body).await
            }
        }
    }
}
