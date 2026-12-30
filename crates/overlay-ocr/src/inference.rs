//! CPU-only PP-OCRv5. One Engine per recognition worker.
#[cfg(not(any(windows, test)))]
pub(crate) struct Engine;
#[cfg(not(any(windows, test)))]
impl Engine {
    pub(crate) fn new() -> Result<Self, String> {
        Err("当前平台不支持本地识别".into())
    }
    pub(crate) fn infer(&mut self, _: &[f32], _: usize) -> Result<Vec<f32>, String> {
        Err("当前平台不支持本地识别".into())
    }
}
#[cfg(any(windows, test))]
pub(crate) use backend::Engine;
#[cfg(any(windows, test))]
mod backend {
    use libloading::Library;
    use ort_sys::*;
    use sha2::{Digest, Sha256};
    use std::{io::Read, ptr::null_mut as nil};
    const BAD: &str = "识别组件异常，请手动修复安装";
    const MODEL: &[u8] = include_bytes!("../models/ppocr_v5.onnx");

    fn library() -> Result<Library, String> {
        #[cfg(windows)]
        let (path, expected) = (
            std::env::current_exe()
                .map_err(|_| BAD)?
                .with_file_name("onnxruntime.dll"),
            "579b636403983254346a5c1d80bd28f1519cd1e284cd204f8d4ff41f8d711559",
        );
        #[cfg(not(windows))]
        let (path, expected) = (
            std::path::PathBuf::from(option_env!("HEXSCOPE_TEST_ORT").ok_or(BAD)?),
            "6c2f8af5def6e533f17383a4f07dc4eabbd4807d242a478b69f62fcfbe3c1dd3",
        );
        if !path.is_absolute() || path.is_symlink() {
            return Err(BAD.into());
        }
        let mut opts = std::fs::File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(1); // FILE_SHARE_READ only, through LoadLibraryExW.
        }
        let file = opts
            .open(&path)
            .map_err(|_| "缺少识别运行库，请手动修复安装")?;
        let mut hash = Sha256::new();
        std::io::copy(&mut (&file).take(64 << 20), &mut hash).map_err(|_| BAD)?;
        if format!("{:x}", hash.finalize()) != expected {
            return Err("识别运行库校验失败，请手动修复 x64 安装".into());
        }
        // SAFETY: pinned binary, absolute path. DLL_LOAD_DIR | SYSTEM32 only.
        #[cfg(windows)]
        let loaded = unsafe { libloading::os::windows::Library::load_with_flags(path, 0x900) }
            .map(Library::from);
        #[cfg(not(windows))]
        let loaded = unsafe { Library::new(path) };
        loaded.map_err(|_| "运行库加载失败，请手动修复 x64 安装及 VC++ 运行库".into())
    }

    struct Handle<T>(*mut T, unsafe extern "system" fn(*mut T));
    impl<T> Drop for Handle<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (self.1)(self.0) }
            }
        }
    }
    // Only used inside the unsafe ORT boundary. Guard out parameters before
    // checking status, so early returns also release partially created objects.
    macro_rules! check {
        ($api:ident, $op:ident($($arg:expr),*)) => {{
            let status = ($api.$op)($($arg),*).0;
            if !status.is_null() {
                ($api.ReleaseStatus)(status);
                return Err(BAD.into());
            }
        }};
    }
    macro_rules! make {
        ($api:ident, $release:ident, $op:ident($($arg:expr),*)) => {{
            let mut h = Handle(nil(), $api.$release);
            check!($api, $op($($arg,)* &mut h.0));
            if h.0.is_null() {
                return Err(BAD.into());
            }
            h
        }};
    }
    // Fields drop in declaration order. Session precedes env and all ORT
    // destructors run before unloading the API table's owning library.
    pub(crate) struct Engine {
        session: Handle<OrtSession>,
        memory: Handle<OrtMemoryInfo>,
        _env: Handle<OrtEnv>,
        api: *const OrtApi,
        _lib: Library,
    }
    impl Engine {
        pub(crate) fn new() -> Result<Self, String> {
            let lib = library()?;
            // SAFETY: ORT 1.22 API v22; the pinned library owns both tables.
            unsafe {
                let base = lib
                    .get::<unsafe extern "system" fn() -> *const OrtApiBase>(b"OrtGetApiBase\0")
                    .map_err(|_| BAD)?();
                let api = ((base.as_ref().ok_or(BAD)?).GetApi)(22)
                    .as_ref()
                    .ok_or(BAD)?;
                let env = make!(
                    api,
                    ReleaseEnv,
                    CreateEnv(
                        OrtLoggingLevel::ORT_LOGGING_LEVEL_ERROR,
                        c"HexScope".as_ptr()
                    )
                );
                check!(api, DisableTelemetryEvents(env.0));
                let opt = make!(api, ReleaseSessionOptions, CreateSessionOptions());
                let threads = std::thread::available_parallelism()
                    .map_or(1, usize::from)
                    .min(4) as i32;
                check!(api, SetIntraOpNumThreads(opt.0, threads));
                let session = make!(
                    api,
                    ReleaseSession,
                    CreateSessionFromArray(env.0, MODEL.as_ptr().cast(), MODEL.len(), opt.0)
                );
                let memory = make!(
                    api,
                    ReleaseMemoryInfo,
                    CreateCpuMemoryInfo(
                        OrtAllocatorType::OrtArenaAllocator,
                        OrtMemType::OrtMemTypeDefault
                    )
                );
                drop(opt);
                Ok(Self {
                    session,
                    memory,
                    _env: env,
                    api,
                    _lib: lib,
                })
            }
        }
        pub(crate) fn infer(&mut self, input: &[f32], width: usize) -> Result<Vec<f32>, String> {
            if !(320..=960).contains(&width)
                || input.len() != 144 * width
                || !input.iter().all(|v| v.is_finite())
            {
                return Err("识别输入异常".into());
            }
            let mut x = input.to_vec();
            let float = ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT;
            // SAFETY: x outlives its borrowed tensor. Synchronous CPU Run uses
            // the pinned graph's exact names. Copy only verified dense f32 output.
            unsafe {
                let api = &*self.api;
                let v = make!(
                    api,
                    ReleaseValue,
                    CreateTensorWithDataAsOrtValue(
                        self.memory.0,
                        x.as_mut_ptr().cast(),
                        x.len() * 4,
                        [1, 3, 48, width as i64].as_ptr(),
                        4,
                        float
                    )
                );
                let y = make!(
                    api,
                    ReleaseValue,
                    Run(
                        self.session.0,
                        nil(),
                        &c"x".as_ptr(),
                        &v.0.cast_const(),
                        1,
                        &c"fetch_name_0".as_ptr(),
                        1
                    )
                );
                let info = make!(
                    api,
                    ReleaseTensorTypeAndShapeInfo,
                    GetTensorTypeAndShape(y.0)
                );
                let mut rank = 0;
                let mut ty = ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
                check!(api, GetDimensionsCount(info.0, &mut rank));
                check!(api, GetTensorElementType(info.0, &mut ty));
                if rank != 3 || ty != float {
                    return Err(BAD.into());
                }
                let mut dims = [0; 3];
                check!(api, GetDimensions(info.0, dims.as_mut_ptr(), 3));
                let steps = (width + 3) / 8;
                if dims != [1, steps as i64, 18385] {
                    return Err(BAD.into());
                }
                let mut data = nil();
                check!(api, GetTensorMutableData(y.0, &mut data));
                if data.is_null() {
                    return Err(BAD.into());
                }
                let out = std::slice::from_raw_parts(data.cast::<f32>(), steps * 18385);
                if !out.iter().all(|v| v.is_finite()) {
                    return Err(BAD.into());
                }
                Ok(out.to_vec())
            }
        }
    }
}
