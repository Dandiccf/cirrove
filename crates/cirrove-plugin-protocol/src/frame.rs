use super::*;
use secrecy::zeroize::Zeroizing;
use serde::de::DeserializeOwned;
use std::io::{self, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

fn length(len: u32, limit: usize) -> io::Result<usize> {
    if len as usize > limit {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(len as usize)
}
fn decode<T: DeserializeOwned>(buf: &[u8]) -> io::Result<T> {
    serde_json::from_slice(buf).map_err(|_| ErrorKind::InvalidData.into())
}
fn encode<T: Serialize>(header: &T, payload: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut buf = Zeroizing::new(Vec::new());
    struct Bounded<'a>(&'a mut Vec<u8>);
    impl io::Write for Bounded<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > MAX_HEADER_BYTES - self.0.len() {
                return Err(ErrorKind::InvalidInput.into());
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Bounded(&mut buf), header).map_err(|_| ErrorKind::InvalidInput)?;
    Ok(buf)
}

/// A failed or interrupted frame poisons this stream. Do not retry on it.
pub async fn read_frame<T: DeserializeOwned>(
    reader: &mut (impl AsyncRead + Unpin),
) -> io::Result<(T, Vec<u8>)> {
    let mut buf = Zeroizing::new(vec![0; length(reader.read_u32().await?, MAX_HEADER_BYTES)?]);
    reader.read_exact(&mut buf).await?;
    let header = decode(&buf)?;
    let mut payload = Zeroizing::new(vec![
        0;
        length(reader.read_u32().await?, MAX_PAYLOAD_BYTES)?
    ]);
    reader.read_exact(&mut payload).await?;
    Ok((header, std::mem::take(&mut *payload)))
}
pub async fn write_frame<T: Serialize>(
    writer: &mut (impl AsyncWrite + Unpin),
    header: &T,
    payload: &[u8],
) -> io::Result<()> {
    let buf = encode(header, payload)?;
    writer.write_u32(buf.len() as u32).await?;
    writer.write_all(&buf).await?;
    writer.write_u32(payload.len() as u32).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}

pub mod sync {
    use super::*;
    fn size(reader: &mut impl io::Read, max: usize) -> io::Result<usize> {
        let mut bytes = [0; 4];
        reader.read_exact(&mut bytes)?;
        length(u32::from_be_bytes(bytes), max)
    }
    pub fn read_frame<T: DeserializeOwned>(reader: &mut impl io::Read) -> io::Result<(T, Vec<u8>)> {
        let mut buf = Zeroizing::new(vec![0; size(reader, MAX_HEADER_BYTES)?]);
        reader.read_exact(&mut buf)?;
        let header = decode(&buf)?;
        let mut payload = Zeroizing::new(vec![0; size(reader, MAX_PAYLOAD_BYTES)?]);
        reader.read_exact(&mut payload)?;
        Ok((header, std::mem::take(&mut *payload)))
    }
    pub fn write_frame<T: Serialize>(
        writer: &mut impl io::Write,
        header: &T,
        payload: &[u8],
    ) -> io::Result<()> {
        let buf = encode(header, payload)?;
        writer.write_all(&(buf.len() as u32).to_be_bytes())?;
        writer.write_all(&buf)?;
        writer.write_all(&(payload.len() as u32).to_be_bytes())?;
        writer.write_all(payload)?;
        writer.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn interoperable_binary_framing() -> io::Result<()> {
        let mut buf = vec![];
        write_frame(&mut buf, &1, &[0, 255]).await?;
        assert_eq!(buf, b"\0\0\0\x011\0\0\0\x02\0\xff");
        assert_eq!(sync::read_frame::<u8>(&mut &buf[..])?, (1, vec![0, 255]));
        let mut other = vec![];
        sync::write_frame(&mut other, &1, &[0, 255])?;
        assert_eq!(buf, other);
        assert_eq!(read_frame::<u8>(&mut &other[..]).await?, (1, vec![0, 255]));
        Ok(())
    }
    #[tokio::test]
    async fn rejects_lengths_before_body() {
        for buf in [
            &b"\x00\x10\x00\x01"[..],
            &b"\0\0\0\x011\x01\x00\x00\x01"[..],
        ] {
            assert_eq!(
                read_frame::<u8>(&mut &buf[..])
                    .await
                    .expect_err("oversize")
                    .kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(
                sync::read_frame::<u8>(&mut &buf[..])
                    .expect_err("oversize")
                    .kind(),
                ErrorKind::InvalidData
            );
        }
    }
}
