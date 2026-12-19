#[cfg(unix)]
#[expect(unsafe_code, reason = "dladdr is a C call")]
mod unix;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "GetModuleHandleExW and GetModuleFileNameW are Win32 calls"
)]
mod windows;

#[cfg(unix)]
use unix::module_of;
#[cfg(windows)]
use windows::module_of;

#[cfg(not(target_arch = "wasm32"))]
pub const HEADING: &str = "frames (instruction pointer, module base and offset):";
#[cfg(target_arch = "wasm32")]
pub const HEADING: &str = "browser stack:";

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Module {
    path: String,
    base: usize,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Frame {
    ip: usize,
    module: Option<Module>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct Frames(Vec<Frame>);

#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub struct Frames(Option<String>);

#[cfg(not(target_arch = "wasm32"))]
impl Frames {
    #[must_use]
    pub(crate) fn capture() -> Self {
        let mut ips = Vec::new();
        backtrace::trace(|frame| {
            ips.push(frame.ip() as usize);
            true
        });
        Self(
            ips.into_iter()
                .map(|ip| Frame {
                    ip,
                    module: module_of(ip),
                })
                .collect(),
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Frames {
    pub(crate) fn offsets(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().filter_map(|frame| {
            let module = frame.module.as_ref()?;
            Some((
                module.path.as_str(),
                frame.ip.wrapping_sub(module.base) as u64,
            ))
        })
    }
}

#[cfg(target_arch = "wasm32")]
impl Frames {
    pub(crate) fn capture() -> Self {
        let error = js_sys::Error::new("Artisan stack");
        let stack = js_sys::Reflect::get(error.as_ref(), &wasm_bindgen::JsValue::from_str("stack"));
        Self(match stack {
            Ok(stack) => stack.as_string(),
            Err(refusal) => Some(format!(
                "the browser refused to read the stack: {refusal:?}"
            )),
        })
    }
}

#[cfg(target_arch = "wasm32")]
impl std::fmt::Display for Frames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "{}",
            self.0.as_deref().unwrap_or("the browser supplied no stack")
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Display for Frames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, frame) in self.0.iter().enumerate() {
            match &frame.module {
                Some(module) => writeln!(
                    f,
                    "{index:>4}: ip=0x{:016x} base=0x{:016x} offset=0x{:x} module={}",
                    frame.ip,
                    module.base,
                    frame.ip.wrapping_sub(module.base),
                    module.path
                )?,
                None => writeln!(f, "{index:>4}: ip=0x{:016x} module=unknown", frame.ip)?,
            }
        }
        Ok(())
    }
}
