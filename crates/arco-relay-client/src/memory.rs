//! Byte reservations held by an incomplete message or serialized reply.
use arco_relay_channel::LIMIT;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};

pub struct Pool {
    host: Arc<Semaphore>,
    devices: Mutex<HashMap<String, Weak<Semaphore>>>,
}
impl Default for Pool {
    fn default() -> Self {
        Self {
            host: Arc::new(Semaphore::new(4 * LIMIT)),
            devices: Mutex::default(),
        }
    }
}
impl Pool {
    pub fn device(&self, id: &str) -> Budget {
        let mut devices = self.devices.lock().unwrap();
        devices.retain(|_, device| device.strong_count() != 0);
        let entry = devices.entry(id.to_owned()).or_default();
        let device = entry.upgrade().unwrap_or_else(|| {
            let device = Arc::new(Semaphore::new(2 * LIMIT));
            *entry = Arc::downgrade(&device);
            device
        });
        Budget {
            host: self.host.clone(),
            device,
        }
    }
}

#[derive(Clone)]
pub struct Budget {
    host: Arc<Semaphore>,
    device: Arc<Semaphore>,
}
impl Budget {
    pub fn lease(&self) -> Lease {
        Lease {
            budget: self.clone(),
            permits: None,
        }
    }
}
pub struct Lease {
    budget: Budget,
    permits: Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
}
impl Lease {
    pub fn reserve(&mut self, size: usize) -> Result<(), TryAcquireError> {
        let reserved = self
            .permits
            .as_ref()
            .map_or(0, |(host, _)| host.num_permits());
        if size <= reserved {
            return Ok(());
        }
        let extra = u32::try_from(size - reserved).map_err(|_| TryAcquireError::NoPermits)?;
        let host = self.budget.host.clone().try_acquire_many_owned(extra)?;
        let device = self.budget.device.clone().try_acquire_many_owned(extra)?;
        if let Some((h, d)) = &mut self.permits {
            h.merge(host);
            d.merge(device);
        } else {
            self.permits = Some((host, device));
        }
        Ok(())
    }
}
#[test]
fn host_and_device_share_capacity_until_drop() {
    let pool = Pool::default();
    let mut a = pool.device("a").lease();
    let mut b = pool.device("a").lease();
    let mut c = pool.device("b").lease();
    a.reserve(LIMIT).unwrap();
    b.reserve(LIMIT).unwrap();
    assert!(b.reserve(LIMIT + 1).is_err());
    c.reserve(2 * LIMIT).unwrap();
    assert!(pool.device("c").lease().reserve(1).is_err());
    drop(a);
    b.reserve(2 * LIMIT).unwrap();
}
