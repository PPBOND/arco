//! What a live event carries to a client that reads images on request.
use super::page::{has_large_image, leave_out_images};
use arco_proto::{ThreadEvent, rpc::ServerEvent};
use std::sync::Arc;

/// The event without the larger images of its item. A generated picture would otherwise go to every
/// such client whole, and twice when the tool's raw output repeats it.
pub(crate) fn without_images(event: Arc<ServerEvent>) -> Arc<ServerEvent> {
    let ServerEvent::Thread {
        event: ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item },
        ..
    } = &*event
    else {
        return event;
    };
    if !has_large_image(item) {
        return event;
    }
    let mut light = ServerEvent::clone(&event);
    if let ServerEvent::Thread {
        event: ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item },
        ..
    } = &mut light
    {
        leave_out_images(std::slice::from_mut(item));
    }
    Arc::new(light)
}
