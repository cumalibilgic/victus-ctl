//! In-memory [`Transport`] for tests: scripted responses per command type,
//! a log of every request, and the firmware's request-shape check.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::protocol::{Error, Request, Response, Transport};

/// WMI "Invalid parameter", returned by the firmware for a bad Size/array combo.
pub const WBEM_E_INVALID_PARAMETER: i32 = 0x8004_1008_u32 as i32;

#[derive(Default)]
pub struct MockTransport {
    responses: HashMap<u32, (Response, bool)>,
    log: RefCell<Vec<Request>>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Scripts a response; `data` is zero-padded to the method's output size,
    /// like the real `hpqBIOSInt*` methods.
    pub fn respond(mut self, command_type: u32, rc: u32, data: &[u8]) -> Self {
        self.responses.insert(
            command_type,
            (
                Response {
                    rc,
                    data: data.to_vec(),
                },
                true,
            ),
        );
        self
    }

    /// Scripts a response that is returned exactly as given (no padding).
    pub fn respond_exact(mut self, command_type: u32, rc: u32, data: &[u8]) -> Self {
        self.responses.insert(
            command_type,
            (
                Response {
                    rc,
                    data: data.to_vec(),
                },
                false,
            ),
        );
        self
    }

    /// Every request received so far, in order.
    pub fn requests(&self) -> Vec<Request> {
        self.log.borrow().clone()
    }
}

impl Transport for MockTransport {
    fn call(&self, req: &Request) -> Result<Response, Error> {
        self.log.borrow_mut().push(req.clone());

        // Same rule the firmware applies. `Request::new` already enforces it,
        // so reaching this means the invariant was broken somewhere.
        if req.size() != 0 && req.size() as usize != req.data().len() {
            return Err(Error::Transport {
                context: "ExecMethod: Invalid parameter".into(),
                hresult: Some(WBEM_E_INVALID_PARAMETER),
            });
        }

        let Some((resp, pad)) = self.responses.get(&req.command_type()) else {
            // Unknown command type, as the BIOS would report it.
            return Ok(Response {
                rc: 4,
                data: vec![],
            });
        };
        let mut resp = resp.clone();
        if *pad && resp.data.len() < req.out().bytes() {
            resp.data.resize(req.out().bytes(), 0);
        }
        Ok(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::OutSize;

    #[test]
    fn pads_to_output_size() {
        let m = MockTransport::new().respond(0x10, 0, &[2]);
        let r = Request::new(0x10, 4, vec![0; 4], OutSize::B4).unwrap();
        assert_eq!(m.call(&r).unwrap().data, [2, 0, 0, 0]);
    }

    #[test]
    fn unknown_command_type_returns_rc4() {
        let m = MockTransport::new();
        let r = Request::new(0x99, 0, vec![], OutSize::B4).unwrap();
        assert_eq!(m.call(&r).unwrap().rc, 4);
    }
}
