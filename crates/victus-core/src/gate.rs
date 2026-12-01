//! A [`Transport`] wrapper that reports every write and, in dry-run mode,
//! never sends it.
//!
//! Reads (see [`crate::protocol::ct::READS`]) pass through unchanged. Any
//! other command type, including unknown ones, counts as a write.

use std::cell::RefCell;

use crate::protocol::{Error, Request, Response, Transport};

/// What the gate does with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A read, passed through.
    Read,
    /// A write, sent to the device.
    Sent,
    /// A write, withheld (dry run).
    Blocked,
}

/// Called for every request, before it is passed on.
pub type Hook = Box<dyn Fn(&Request, Action)>;

pub struct Gate<T: Transport> {
    inner: T,
    dry_run: bool,
    hook: Hook,
    blocked: RefCell<Vec<Request>>,
}

impl<T: Transport> Gate<T> {
    /// `hook` sees every request together with what the gate does with it.
    pub fn new(inner: T, dry_run: bool, hook: impl Fn(&Request, Action) + 'static) -> Self {
        Self {
            inner,
            dry_run,
            hook: Box::new(hook),
            blocked: RefCell::new(Vec::new()),
        }
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// Writes withheld so far in dry-run mode.
    pub fn blocked(&self) -> Vec<Request> {
        self.blocked.borrow().clone()
    }
}

impl<T: Transport> Transport for Gate<T> {
    fn call(&self, req: &Request) -> Result<Response, Error> {
        if !req.is_write() {
            (self.hook)(req, Action::Read);
            return self.inner.call(req);
        }
        (self.hook)(
            req,
            if self.dry_run {
                Action::Blocked
            } else {
                Action::Sent
            },
        );
        if self.dry_run {
            self.blocked.borrow_mut().push(req.clone());
            return Ok(Response {
                rc: 0,
                data: vec![0; req.out().bytes()],
            });
        }
        self.inner.call(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{GpuPreset, Victus};
    use crate::mock::MockTransport;
    use std::rc::Rc;

    fn device() -> MockTransport {
        MockTransport::new()
            .respond(0x10, 0, &[2])
            .respond(0x21, 0, &[0, 1, 1, 87])
            .respond(0x27, 0, &[])
            .respond(0x2E, 0, &[])
            .respond(0x22, 0, &[])
    }

    #[test]
    fn dry_run_forwards_reads_and_withholds_writes() {
        let m = device();
        let gate = Gate::new(&m, true, |_, _| {});
        let v = Victus::new(&gate);
        v.set_gpu_preset(GpuPreset::Performance).unwrap();
        v.fan_auto().unwrap();

        let reached: Vec<u32> = m.requests().iter().map(|r| r.command_type()).collect();
        assert_eq!(reached, [0x21], "only reads may reach the device");

        let blocked: Vec<(u32, Vec<u8>)> = gate
            .blocked()
            .iter()
            .map(|r| (r.command_type(), r.data().to_vec()))
            .collect();
        assert_eq!(
            blocked,
            [
                (0x22, vec![1, 1, 1, 87]),
                (0x10, vec![0; 4]),
                (0x27, vec![0; 4]),
                (0x2E, vec![30, 30])
            ]
        );
    }

    #[test]
    fn live_mode_sends_writes_and_reports_them() {
        let m = device();
        let log = Rc::new(RefCell::new(Vec::new()));
        let l = log.clone();
        let gate = Gate::new(&m, false, move |r, a| {
            l.borrow_mut().push((r.command_type(), a))
        });
        Victus::new(&gate).set_fan_max(true).unwrap();

        let reached: Vec<u32> = m.requests().iter().map(|r| r.command_type()).collect();
        assert_eq!(reached, [0x10, 0x27]);
        assert_eq!(*log.borrow(), [(0x10, Action::Sent), (0x27, Action::Sent)]);
        assert!(gate.blocked().is_empty());
    }
}
