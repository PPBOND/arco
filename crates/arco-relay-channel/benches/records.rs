use arco_relay_channel::{Auth, Channel, FRAGMENT, Handshake, Target, generate_keypair};
use std::hint::black_box;
use std::time::Instant;

fn channels() -> anyhow::Result<(Channel, Channel)> {
    let (host, host_key) = generate_keypair()?;
    let (device, _) = generate_keypair()?;
    let target = Target {
        origin: "https://relay.example.org".into(),
        route: "A".repeat(32),
        host_key,
    };
    let id = "A".repeat(22);
    let mut a = Handshake::initiator(&target, &device, &id, None)?;
    let first = a.write(None)?;
    let (mut b, msg) = Handshake::responder(&target, &host, &id, None, &first)?;
    b.read(msg)?;
    a.read(&b.write(None)?)?;
    let (mut a, mut b) = (a.split()?, b.split()?);
    b.verify(&a.auth(&Auth::Confirm {})?)?;
    a.verify(&b.auth(&Auth::Accepted {
        device_id: "bench".into(),
        parent_id: id,
    })?)?;
    Ok((a, b))
}

fn main() -> anyhow::Result<()> {
    let (mut tx, mut rx) = channels()?;
    for (size, iterations) in [(512, 100_000), (16_384, 8_000)] {
        let data = vec![b'x'; size];
        let mut samples = Vec::new();
        let mut transfer = || -> anyhow::Result<String> {
            let mut result = None;
            for offset in (0..size).step_by(FRAGMENT) {
                let ciphertext = tx.encode(black_box(&data), offset)?;
                result = rx.decode(black_box(&ciphertext))?;
            }
            Ok(result.expect("complete message"))
        };
        for _ in 0..128 {
            assert_eq!(transfer()?.as_bytes(), data);
        }
        for _ in 0..7 {
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(transfer()?);
            }
            samples.push(start.elapsed().as_nanos() / iterations);
            assert_eq!(transfer()?.as_bytes(), data);
        }
        samples.sort_unstable();
        println!(
            "{size} bytes: median {} ns/message, samples {samples:?}",
            samples[3]
        );
    }
    Ok(())
}
