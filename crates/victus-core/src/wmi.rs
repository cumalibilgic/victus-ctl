//! Real [`Transport`] over COM/WMI: `root\wmi : hpqBIntM.hpqBIOSInt*`.
//!
//! Each call builds an embedded `hpqBDataIn` object (`SpawnInstance`), sets
//! `Sign`/`hpqBData` as `VT_ARRAY | VT_UI1` safearrays and the `u32` fields as
//! `VT_I4`, passes it as `InData` to `IWbemServices::ExecMethod`, and reads
//! `rwReturnCode` / `Data` back from the embedded `OutData` object.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::{IUnknown, Interface, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::RPC_E_TOO_LATE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VariantClear, VARENUM, VARIANT, VT_ARRAY, VT_BSTR, VT_EMPTY, VT_I4, VT_NULL, VT_R4, VT_R8,
    VT_UI1, VT_UI4, VT_UNKNOWN,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

use crate::protocol::{Error, Request, Response, Transport, SIGN};
use crate::thermal::SensorRow;

const NAMESPACE: &str = r"root\wmi";
const CLASS: &str = "hpqBIntM";
const DATA_IN_CLASS: &str = "hpqBDataIn";
const WBEM_E_ACCESS_DENIED: i32 = 0x8004_1003_u32 as i32;

fn wmi_err(context: impl Into<String>) -> impl FnOnce(windows::core::Error) -> Error {
    let context = context.into();
    move |e| Error::Transport {
        context: format!("{context}: {}", e.message()),
        hresult: Some(e.code().0),
    }
}

/// Owns a `VARIANT` and releases whatever it holds on drop.
struct OwnedVariant(VARIANT);

impl OwnedVariant {
    fn empty() -> Self {
        Self(VARIANT::default())
    }

    fn i4(v: i32) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = v;
        }
        Self(var)
    }

    fn bstr(s: &str) -> Self {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(s));
        }
        Self(var)
    }

    fn bytes(data: &[u8]) -> Result<Self, Error> {
        unsafe {
            let psa = SafeArrayCreateVector(VT_UI1, 0, data.len() as u32);
            if psa.is_null() {
                return Err(Error::Transport {
                    context: "SafeArrayCreateVector failed".into(),
                    hresult: None,
                });
            }
            // Owned by the variant from here on, so VariantClear frees it.
            let mut var = VARIANT::default();
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VARENUM(VT_ARRAY.0 | VT_UI1.0);
            inner.Anonymous.parray = psa;
            let var = Self(var);
            if !data.is_empty() {
                let mut p = std::ptr::null_mut();
                SafeArrayAccessData(psa, &mut p).map_err(wmi_err("SafeArrayAccessData"))?;
                std::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, data.len());
                SafeArrayUnaccessData(psa).map_err(wmi_err("SafeArrayUnaccessData"))?;
            }
            Ok(var)
        }
    }

    fn object(obj: &IWbemClassObject) -> Result<Self, Error> {
        let unk: IUnknown = obj.cast().map_err(wmi_err("cast to IUnknown"))?;
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_UNKNOWN;
            inner.Anonymous.punkVal = ManuallyDrop::new(Some(unk));
        }
        Ok(Self(var))
    }

    fn vt(&self) -> VARENUM {
        unsafe { self.0.Anonymous.Anonymous.vt }
    }

    fn as_u32(&self) -> Option<u32> {
        let vt = self.vt();
        unsafe {
            let v = &self.0.Anonymous.Anonymous.Anonymous;
            if vt == VT_I4 {
                Some(v.lVal as u32)
            } else if vt == VT_UI4 {
                Some(v.ulVal)
            } else {
                None
            }
        }
    }

    fn as_f32(&self) -> Option<f32> {
        let vt = self.vt();
        unsafe {
            let v = &self.0.Anonymous.Anonymous.Anonymous;
            if vt == VT_R4 {
                Some(v.fltVal)
            } else if vt == VT_R8 {
                Some(v.dblVal as f32)
            } else {
                None
            }
        }
    }

    fn as_string(&self) -> Option<String> {
        if self.vt() != VT_BSTR {
            return None;
        }
        unsafe { Some(self.0.Anonymous.Anonymous.Anonymous.bstrVal.to_string()) }
    }

    fn as_bytes(&self) -> Result<Option<Vec<u8>>, Error> {
        let vt = self.vt();
        if vt == VT_NULL || vt == VT_EMPTY {
            return Ok(None);
        }
        if vt != VARENUM(VT_ARRAY.0 | VT_UI1.0) {
            return Err(Error::Transport {
                context: format!("expected uint8[] but got VARTYPE {:#x}", vt.0),
                hresult: None,
            });
        }
        unsafe {
            let psa = self.0.Anonymous.Anonymous.Anonymous.parray;
            if psa.is_null() {
                return Ok(Some(Vec::new()));
            }
            let lo = SafeArrayGetLBound(psa, 1).map_err(wmi_err("SafeArrayGetLBound"))?;
            let hi = SafeArrayGetUBound(psa, 1).map_err(wmi_err("SafeArrayGetUBound"))?;
            let len = (hi - lo + 1).max(0) as usize;
            let mut out = vec![0u8; len];
            if len > 0 {
                let mut p = std::ptr::null_mut();
                SafeArrayAccessData(psa, &mut p).map_err(wmi_err("SafeArrayAccessData"))?;
                std::ptr::copy_nonoverlapping(p as *const u8, out.as_mut_ptr(), len);
                SafeArrayUnaccessData(psa).map_err(wmi_err("SafeArrayUnaccessData"))?;
            }
            Ok(Some(out))
        }
    }

    fn as_object(&self) -> Result<IWbemClassObject, Error> {
        if self.vt() != VT_UNKNOWN {
            return Err(Error::Transport {
                context: format!(
                    "expected embedded object but got VARTYPE {:#x}",
                    self.vt().0
                ),
                hresult: None,
            });
        }
        unsafe {
            match &*self.0.Anonymous.Anonymous.Anonymous.punkVal {
                Some(unk) => unk.cast().map_err(wmi_err("cast to IWbemClassObject")),
                None => Err(Error::Transport {
                    context: "embedded object is null".into(),
                    hresult: None,
                }),
            }
        }
    }
}

impl Drop for OwnedVariant {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

fn get(obj: &IWbemClassObject, name: &str) -> Result<OwnedVariant, Error> {
    let mut v = OwnedVariant::empty();
    let h = HSTRING::from(name);
    unsafe { obj.Get(PCWSTR(h.as_ptr()), 0, &mut v.0, None, None) }
        .map_err(wmi_err(format!("Get({name})")))?;
    Ok(v)
}

fn put(obj: &IWbemClassObject, name: &str, v: &OwnedVariant) -> Result<(), Error> {
    let h = HSTRING::from(name);
    unsafe { obj.Put(PCWSTR(h.as_ptr()), 0, &v.0, 0) }.map_err(wmi_err(format!("Put({name})")))
}

/// Balances a successful `CoInitializeEx`.
struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct Inner {
    services: IWbemServices,
    data_in_class: IWbemClassObject,
    method_class: IWbemClassObject,
    in_signatures: RefCell<HashMap<&'static str, IWbemClassObject>>,
    object_path: BSTR,
    instance_name: String,
}

/// WMI connection to the first `hpqBIntM` instance. Single-threaded.
pub struct WmiTransport {
    inner: Inner,
    // Declared last: COM objects in `inner` are released before CoUninitialize.
    _com: ComGuard,
}

impl WmiTransport {
    /// Initialises COM, connects to `root\wmi` and enumerates `hpqBIntM`.
    pub fn connect() -> Result<Self, Error> {
        let (services, com) = connect_namespace(NAMESPACE)?;
        unsafe {
            let (object_path, instance_name) = find_instance(&services)?;
            let method_class = get_object(&services, CLASS)?;
            let data_in_class = get_object(&services, DATA_IN_CLASS)?;

            Ok(Self {
                inner: Inner {
                    services,
                    data_in_class,
                    method_class,
                    in_signatures: RefCell::new(HashMap::new()),
                    object_path,
                    instance_name,
                },
                _com: com,
            })
        }
    }

    /// `InstanceName` of the instance in use, e.g. `ACPI\PNP0C14\0_0`.
    pub fn instance_name(&self) -> &str {
        &self.inner.instance_name
    }

    fn in_params(&self, method: &'static str) -> Result<IWbemClassObject, Error> {
        let mut cache = self.inner.in_signatures.borrow_mut();
        if !cache.contains_key(method) {
            let mut sig: Option<IWbemClassObject> = None;
            let h = HSTRING::from(method);
            unsafe {
                self.inner.method_class.GetMethod(
                    PCWSTR(h.as_ptr()),
                    0,
                    &mut sig,
                    std::ptr::null_mut(),
                )
            }
            .map_err(wmi_err(format!("GetMethod({method})")))?;
            let sig = sig.ok_or_else(|| Error::Transport {
                context: format!("{method} has no input signature"),
                hresult: None,
            })?;
            cache.insert(method, sig);
        }
        unsafe { cache[method].SpawnInstance(0) }
            .map_err(wmi_err(format!("SpawnInstance({method} in-params)")))
    }
}

/// Initialises COM on this thread and connects to a WMI namespace.
fn connect_namespace(namespace: &str) -> Result<(IWbemServices, ComGuard), Error> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        // S_FALSE (already initialised) still needs a matching CoUninitialize;
        // RPC_E_CHANGED_MODE does not, and COM stays usable.
        let com = ComGuard(hr.is_ok());

        if let Err(e) = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        ) {
            if e.code() != RPC_E_TOO_LATE {
                return Err(wmi_err("CoInitializeSecurity")(e));
            }
        }

        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
            .map_err(wmi_err("CoCreateInstance(WbemLocator)"))?;
        let services = locator
            .ConnectServer(
                &BSTR::from(namespace),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None::<&IWbemContext>,
            )
            .map_err(wmi_err(format!("ConnectServer({namespace})")))?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .map_err(wmi_err("CoSetProxyBlanket"))?;
        Ok((services, com))
    }
}

/// A read-only WQL connection to another namespace (used for hardware
/// monitors' sensors, see [`crate::sensors::CpuSensor`]).
pub struct WmiQuery {
    services: IWbemServices,
    // Declared last: released after `services`.
    _com: ComGuard,
}

/// Upper bound for one enumeration step, so a hung provider cannot block
/// the tray's message loop for long.
const QUERY_TIMEOUT_MS: i32 = 2_000;

impl WmiQuery {
    pub fn connect(namespace: &str) -> Result<Self, Error> {
        let (services, com) = connect_namespace(namespace)?;
        Ok(Self {
            services,
            _com: com,
        })
    }

    /// Runs a WQL query and returns the matching objects.
    fn query(&self, wql: &str) -> Result<Vec<IWbemClassObject>, Error> {
        let en: IEnumWbemClassObject = unsafe {
            self.services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None::<&IWbemContext>,
            )
        }
        .map_err(wmi_err(format!("ExecQuery({wql})")))?;
        let mut out = Vec::new();
        loop {
            let mut objs = [None];
            let mut returned = 0u32;
            let hr = unsafe { en.Next(QUERY_TIMEOUT_MS, &mut objs, &mut returned) };
            if hr.is_err() {
                return Err(Error::Transport {
                    context: format!("enumerating {wql}"),
                    hresult: Some(hr.0),
                });
            }
            match objs[0].take() {
                Some(o) if returned == 1 => out.push(o),
                // WBEM_S_FALSE: no more objects; WBEM_S_TIMEDOUT: give up.
                _ => break,
            }
        }
        Ok(out)
    }

    /// Every `Sensor` with `SensorType = 'Temperature'` (LibreHardwareMonitor
    /// / OpenHardwareMonitor schema).
    pub fn temperature_sensors(&self) -> Result<Vec<SensorRow>, Error> {
        let objs = self
            .query("SELECT Name, Identifier, Value FROM Sensor WHERE SensorType = 'Temperature'")?;
        Ok(objs
            .iter()
            .filter_map(|o| {
                Some(SensorRow {
                    name: get(o, "Name").ok()?.as_string()?,
                    identifier: get(o, "Identifier").ok()?.as_string()?,
                    value: get(o, "Value").ok()?.as_f32()?,
                })
            })
            .collect())
    }
}

unsafe fn get_object(services: &IWbemServices, path: &str) -> Result<IWbemClassObject, Error> {
    let mut obj: Option<IWbemClassObject> = None;
    services
        .GetObject(
            &BSTR::from(path),
            WBEM_GENERIC_FLAG_TYPE(0),
            None::<&IWbemContext>,
            Some(&mut obj),
            None,
        )
        .map_err(wmi_err(format!("GetObject({path})")))?;
    obj.ok_or_else(|| Error::Transport {
        context: format!("GetObject({path}) returned nothing"),
        hresult: None,
    })
}

unsafe fn find_instance(services: &IWbemServices) -> Result<(BSTR, String), Error> {
    let en: IEnumWbemClassObject = services
        .CreateInstanceEnum(
            &BSTR::from(CLASS),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None::<&IWbemContext>,
        )
        .map_err(|e| {
            if e.code().0 == WBEM_E_ACCESS_DENIED {
                Error::NoInstance
            } else {
                wmi_err(format!("CreateInstanceEnum({CLASS})"))(e)
            }
        })?;
    let mut objs = [None];
    let mut returned = 0u32;
    let hr = en.Next(WBEM_INFINITE, &mut objs, &mut returned);
    if hr.is_err() {
        if hr.0 == WBEM_E_ACCESS_DENIED {
            return Err(Error::NoInstance);
        }
        return Err(Error::Transport {
            context: format!("enumerating {CLASS}"),
            hresult: Some(hr.0),
        });
    }
    let Some(obj) = objs[0].take().filter(|_| returned == 1) else {
        return Err(Error::NoInstance);
    };
    let path = get(&obj, "__RELPATH")?
        .as_string()
        .ok_or_else(|| Error::Transport {
            context: "instance has no __RELPATH".into(),
            hresult: None,
        })?;
    let name = get(&obj, "InstanceName")?.as_string().unwrap_or_default();
    Ok((BSTR::from(path), name))
}

impl Transport for WmiTransport {
    fn call(&self, req: &Request) -> Result<Response, Error> {
        let i = &self.inner;
        let method = req.out().method_name();

        let data_in = unsafe { i.data_in_class.SpawnInstance(0) }
            .map_err(wmi_err("SpawnInstance(hpqBDataIn)"))?;
        put(
            &data_in,
            "InstanceName",
            &OwnedVariant::bstr(&i.instance_name),
        )?;
        put(&data_in, "Sign", &OwnedVariant::bytes(&SIGN)?)?;
        put(&data_in, "Command", &OwnedVariant::i4(req.command() as i32))?;
        put(
            &data_in,
            "CommandType",
            &OwnedVariant::i4(req.command_type() as i32),
        )?;
        put(&data_in, "Size", &OwnedVariant::i4(req.size() as i32))?;
        put(&data_in, "hpqBData", &OwnedVariant::bytes(req.data())?)?;

        let in_params = self.in_params(method)?;
        put(&in_params, "InData", &OwnedVariant::object(&data_in)?)?;

        let mut out: Option<IWbemClassObject> = None;
        unsafe {
            i.services.ExecMethod(
                &i.object_path,
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None::<&IWbemContext>,
                &in_params,
                Some(&mut out),
                None,
            )
        }
        .map_err(wmi_err(format!(
            "ExecMethod({method}, type 0x{:02X})",
            req.command_type()
        )))?;

        let out = out.ok_or_else(|| Error::Transport {
            context: format!("{method} returned no out-params"),
            hresult: None,
        })?;
        let out_data = get(&out, "OutData")?.as_object()?;
        let rc = get(&out_data, "rwReturnCode")?
            .as_u32()
            .ok_or_else(|| Error::Transport {
                context: "OutData.rwReturnCode missing or not uint32".into(),
                hresult: None,
            })?;
        // hpqBIOSInt0 has no Data property.
        let data = match get(&out_data, "Data") {
            Ok(v) => v.as_bytes()?.unwrap_or_default(),
            Err(_) if req.out().bytes() == 0 => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Response { rc, data })
    }
}
