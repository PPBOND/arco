use super::*;
use crate::{Handshake, Invitation, Target, generate_key, generate_keypair, origin};
use arco_relay_wire::{encode, random};

fn fixture() -> Result<(Target, [u8; 32], Invitation)> {
    let (key, host_key) = generate_keypair()?;
    let target = Target {
        origin: "https://example.org".into(),
        route: random::<24>()?,
        host_key,
    };
    let inv = Invitation::create(target.clone(), u64::MAX)?;
    Ok((target, key, inv))
}
fn channels(pair: bool) -> Result<(Channel, Channel)> {
    let (t, k, inv) = fixture()?;
    let device = generate_key()?;
    let id = arco_relay_wire::random_bytes()?;
    let inv = pair.then_some(&inv);
    let mut left = Handshake::initiator(&t, &device, &id, inv)?;
    let first = left.write(inv)?;
    let (mut right, msg) =
        Handshake::responder(&t, &k, &id, inv, &first[if pair { 16 } else { 0 }..])?;
    right.read(msg)?;
    left.read(&right.write(None)?)?;
    assert_eq!(left.fingerprint(), right.fingerprint());
    let mut a = left.split()?;
    let mut b = right.split()?;
    assert!(a.encode(b"early", 0).is_err());
    assert!(matches!(
        b.verify(&a.auth(&Auth::Confirm {})?)?,
        Auth::Confirm {}
    ));
    let response = if pair {
        Auth::Paired(id)
    } else {
        Auth::Accepted(id)
    };
    let reply = b.auth(&response)?;
    assert_eq!(reply.len(), 17 + TAG);
    assert_eq!(Auth::device_bytes(&a.verify(&reply)?.device(pair)?)?, id);
    Ok((a, b))
}
#[test]
fn invitation_and_handshake_binding() -> Result<()> {
    let (target, key, inv) = fixture()?;
    let raw = inv.package()?;
    assert!(Invitation::parse(&raw)?.target() == target);
    for bad in [
        "https://u:p@host",
        "http://example.org",
        "https://example.org/#f",
        "https://example.org/../",
        "https://example.org?bad",
    ] {
        assert!(origin(bad).is_err());
    }
    assert!(Invitation::parse(&format!("ARCO1.{}", encode(br#"{"v":1,"v":1}"#))).is_err());
    assert!(Invitation::parse(&Invitation::create(target.clone(), 0)?.package()?).is_err());
    let id = arco_relay_wire::random_bytes()?;
    let first =
        Handshake::initiator(&target, &generate_key()?, &id, Some(&inv))?.write(Some(&inv))?;
    let (mut wrong, msg) = Handshake::responder(
        &target,
        &key,
        &arco_relay_wire::random_bytes()?,
        Some(&inv),
        &first[16..],
    )?;
    assert!(wrong.read(msg).is_err());
    let mut modified = first[16..].to_vec();
    modified[0] = 99;
    assert!(Handshake::responder(&target, &key, &id, Some(&inv), &modified).is_err());
    modified[0] = if first[16] == 1 { 2 } else { 1 };
    let (mut wrong, msg) = Handshake::responder(&target, &key, &id, Some(&inv), &modified)?;
    assert!(wrong.read(msg).is_err());
    channels(true)?;
    Ok(())
}

#[test]
fn both_suites_bind_the_session() -> Result<()> {
    use crate::Suite;
    for suite in [Suite::ChaCha, Suite::Aes] {
        for pair in [false, true] {
            let (target, key, inv) = fixture()?;
            let inv = pair.then_some(&inv);
            let id = arco_relay_wire::random_bytes()?;
            let mut a = Handshake::start(&target, &generate_key()?, &id, inv, true, suite)?;
            let first = a.write(inv)?;
            assert_eq!(first[if pair { 16 } else { 0 }], suite as u8);
            let (mut b, msg) =
                Handshake::responder(&target, &key, &id, inv, &first[if pair { 16 } else { 0 }..])?;
            b.read(msg)?;
            a.read(&b.write(None)?)?;
            assert_eq!(a.fingerprint(), b.fingerprint());
            let (mut a, mut b) = (a.split()?, b.split()?);
            b.verify(&a.auth(&Auth::Confirm {})?)?;
            a.verify(&b.auth(&Auth::Paired(id))?)?;
            assert_eq!(b.decode(&a.encode(b"hello", 0)?)?.as_deref(), Some("hello"));
        }
    }
    Ok(())
}
#[test]
fn authentication_records_are_exact_and_bound_to_purpose() {
    for bytes in [&[][..], &[0], &[1, 0], &[2; 16], &[3; 18], &[4, 0], b"{}"] {
        assert!(Auth::parse(bytes).is_err());
    }
    assert!(Auth::Accepted([4; 16]).device(true).is_err());
    assert!(Auth::Paired([4; 16]).device(false).is_err());
    assert!(Auth::device_bytes("relay:bad").is_err());
    assert!(Auth::device_bytes("AAAAAAAAAAAAAAAAAAAAAA").is_err());
}
#[test]
fn fragments_and_replay() -> Result<()> {
    let (mut a, mut b) = channels(false)?;
    for size in [
        1,
        FRAGMENT - 1,
        FRAGMENT,
        FRAGMENT + 1,
        FRAGMENT * 2,
        FRAGMENT * 2 + 1,
        1024 * 1024,
        LIMIT,
    ] {
        let bytes = vec![b'X'; size];
        for start in (0..size).step_by(FRAGMENT) {
            let packet = a.encode(&bytes, start)?;
            if size <= FRAGMENT {
                assert_eq!(packet.len(), size + TAG);
            }
            if size > FRAGMENT && start == 0 {
                assert_eq!(packet.len(), FRAME);
            }
            let result = b.decode(&packet)?;
            if start + FRAGMENT >= size {
                assert_eq!(result.unwrap().as_bytes(), bytes)
            } else {
                assert!(result.is_none())
            }
        }
    }
    assert!(a.encode(&vec![1; LIMIT + 1], 0).is_err());
    let data = a.encode(b"one", 0)?;
    b.decode(&data)?;
    assert!(b.decode(&data).is_err());
    Ok(())
}
#[test]
fn priority_reply_keeps_bulk_offset_and_final_record_unambiguous() -> Result<()> {
    use crate::packet::{self, Kind};
    let (mut client, mut host) = channels(false)?;
    let mut reply = vec![0x80];
    packet::finish(&mut reply, Kind::Reply, 77)?;
    for tail in [1, reply.len(), PRIORITY_LIMIT, FRAGMENT] {
        let data = vec![0xff; FRAGMENT * 2 + tail];
        assert!(client.decode_response(&host.encode(&data, 0)?)?.is_none());
        assert!(host.can_reply());
        assert!(host.encode_reply(&[0; 8]).is_err());
        let urgent = host.encode_reply(&reply)?;
        assert_eq!(client.decode_response(&urgent)?, Some(reply.clone()));
        assert!(client.assembling());
        assert!(
            client
                .decode_response(&host.encode(&data, FRAGMENT)?)?
                .is_none()
        );
        assert!(!host.can_reply());
        assert!(host.encode_reply(&reply).is_err());
        let final_record = host.encode(&data, FRAGMENT * 2)?;
        assert_eq!(client.decode_response(&final_record)?, Some(data));
        assert!(!client.assembling());
    }
    Ok(())
}

#[test]
fn invalid_lengths_order_and_tampering() -> Result<()> {
    for declared in [0, FRAGMENT, LIMIT + 1] {
        let (mut a, mut b) = channels(false)?;
        let mut plain = vec![0; FRAGMENT + PREFIX];
        plain[..PREFIX].copy_from_slice(&(declared as u32).to_be_bytes());
        assert!(b.decode(&a.seal(&plain)?).is_err());
    }
    let (mut a, mut b) = channels(false)?;
    assert!(b.decode(&a.seal(&vec![0; FRAGMENT + 1])?).is_err());
    let (mut a, mut b) = channels(false)?;
    let data = vec![b'a'; FRAGMENT + 3];
    assert!(a.encode(&data, FRAGMENT).is_err());
    assert!(b.decode(&a.encode(&data, 0)?)?.is_none());
    assert_eq!(b.total(), data.len());
    assert!(a.encode(b"unexpected", 0).is_err());
    assert!(b.decode(&a.seal(b"X")?).is_err());
    let (mut a, mut b) = channels(false)?;
    let mut cipher = a.encode(b"test", 0)?;
    cipher[2] ^= 1;
    assert!(b.decode(&cipher).is_err());
    Ok(())
}
