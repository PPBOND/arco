use std::{borrow::Cow, sync::Arc, time::Duration};

use cpui::{AnimatedGif, Bitmap};
use gif::{DisposalMethod, Encoder, Frame, Repeat};

#[test]
fn composes_partial_frames_and_stops_after_the_requested_repeat() {
    let mut bytes = Vec::new();
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    {
        let mut encoder = Encoder::new(
            &mut bytes,
            2,
            1,
            &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
        )
        .unwrap();
        encoder.set_repeat(Repeat::Finite(1)).unwrap();
        for (left, indices, dispose) in [
            (0, vec![1, 1], DisposalMethod::Keep),
            (0, vec![2], DisposalMethod::Previous),
            (0, vec![0, 3], DisposalMethod::Background),
            (0, vec![2], DisposalMethod::Keep),
        ] {
            encoder
                .write_frame(&Frame {
                    left,
                    width: indices.len() as u16,
                    height: 1,
                    transparent: Some(0),
                    buffer: Cow::Owned(indices),
                    dispose,
                    delay: 4,
                    ..Default::default()
                })
                .unwrap();
        }
    }
    let mut gif = AnimatedGif::decode(Arc::from(bytes)).unwrap();
    for _ in 0..2 {
        for pixels in [[red, red], [green, red], [red, blue], [green, [0; 4]]] {
            assert_eq!(gif.delay(), Some(Duration::from_millis(40)));
            assert_eq!(
                gif.bitmap(),
                &Bitmap::from_rgba(2, 1, pixels.concat()).unwrap()
            );
            gif.advance().unwrap();
        }
    }
    assert_eq!(gif.delay(), None);
    gif.advance().unwrap();
    assert_eq!(
        gif.bitmap(),
        &Bitmap::from_rgba(2, 1, [green, [0; 4]].concat()).unwrap()
    );
}

#[test]
fn rejects_invalid_data_and_oversized_logical_screen() {
    assert!(AnimatedGif::decode(Arc::from(&b"not a gif"[..])).is_err());
    let bytes=b"GIF89a\xff\xff\xff\xff\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
    assert!(AnimatedGif::decode(Arc::from(bytes.as_slice())).is_err());
}
