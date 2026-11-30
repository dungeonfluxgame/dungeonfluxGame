//! A real minimal client for the package tests: a WebAssembly module that imports one function
//! from the loader and exports a memory and the start function `wasm-bindgen` names
//! `__wbindgen_start`, which calls that import (the page mounting); the loader, shaped as
//! `wasm-bindgen --target web` writes it, whose default export fetches the module, instantiates it
//! with that import and runs the start; and a PNG of one pixel.

/// The module name the module's import is under, as `wasm-bindgen` names it.
pub const IMPORT_MODULE: &str = "./df_playground_bg.js";
/// The function the module imports.
pub const IMPORT_FIELD: &str = "__wbg_alert_0";

/// The number as the WebAssembly binary format writes it: seven bits to a byte, low first.
pub fn leb128(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

fn name(text: &str) -> Vec<u8> {
    let mut bytes = leb128(text.len());
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn section(id: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![id];
    bytes.extend(leb128(body.len()));
    bytes.extend_from_slice(body);
    bytes
}

/// The start function the module exports and the loader runs.
pub const START_EXPORT: &str = "__wbindgen_start";

/// A valid module that imports `IMPORT_MODULE` `IMPORT_FIELD` (a function taking nothing), defines
/// one function that calls it and exports that as `START_EXPORT` beside a memory, followed by a
/// custom section that pads it to about `padding` bytes more.
pub fn minimal_module(padding: usize) -> Vec<u8> {
    let mut module = vec![0, b'a', b's', b'm', 1, 0, 0, 0];
    module.extend(section(1, &[1, 0x60, 0, 0]));
    let mut import = vec![1];
    import.extend(name(IMPORT_MODULE));
    import.extend(name(IMPORT_FIELD));
    import.extend([0, 0]);
    module.extend(section(2, &import));
    module.extend(section(3, &[1, 0]));
    module.extend(section(5, &[1, 0, 1]));
    let mut exports = vec![2];
    exports.extend(name("memory"));
    exports.extend([2, 0]);
    exports.extend(name(START_EXPORT));
    exports.extend([0, 1]);
    module.extend(section(7, &exports));
    // One body: no locals, `call 0` (the import), `end`.
    module.extend(section(10, &[1, 4, 0, 0x10, 0, 0x0b]));
    if padding > 0 {
        let mut custom = name("pad");
        custom.resize(custom.len() + padding, 0);
        module.extend(section(0, &custom));
    }
    module
}

/// The loader for `minimal_module`, laid out as `wasm-bindgen --target web` writes it: an
/// import-free ES module whose default export, run with no argument, fetches the module next to
/// itself, instantiates it with the import registered under its module name (which marks the page
/// mounted) and runs its start.
pub fn minimal_loader() -> String {
    format!(
        concat!(
            "let wasm;\n",
            "function __wbg_get_imports() {{\n",
            "  const import0 = {{\n",
            "    {field}: function() {{ document.body.dataset.mounted = 'yes'; }},\n",
            "  }};\n",
            "  return {{ \"{module}\": import0 }};\n",
            "}}\n",
            "function __wbg_finalize_init(instance, module) {{\n",
            "  wasm = instance.exports;\n",
            "  wasm.{start}();\n",
            "  return wasm.memory;\n",
            "}}\n",
            "async function __wbg_load(module, imports) {{\n",
            "  return await WebAssembly.instantiateStreaming(module, imports);\n",
            "}}\n",
            "async function __wbg_init(module_or_path) {{\n",
            "  if (module_or_path === undefined) {{\n",
            "    module_or_path = new URL('df_playground_bg.wasm', import.meta.url);\n",
            "  }}\n",
            "  const imports = __wbg_get_imports();\n",
            "  const response = await fetch(module_or_path);\n",
            "  const {{ instance, module }} = await __wbg_load(response, imports);\n",
            "  return __wbg_finalize_init(instance, module);\n",
            "}}\n",
            "export {{ __wbg_init as default }};\n"
        ),
        module = IMPORT_MODULE,
        field = IMPORT_FIELD,
        start = START_EXPORT,
    )
}

/// The CRC-32 a PNG chunk carries over its type and data.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(data.len())
        .expect("a small chunk")
        .to_be_bytes()
        .to_vec();
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    bytes.extend_from_slice(&body);
    bytes.extend(crc32(&body).to_be_bytes());
    bytes
}

/// A PNG of `width` by `height` clear pixels: the signature, an `IHDR`, one `IDAT` holding a stored
/// zlib stream of the rows, and the closing `IEND`, every chunk with its CRC.
pub fn minimal_png(width: u32, height: u32) -> Vec<u8> {
    png_of(width, height, width, height)
}

/// A PNG whose `IHDR` says `width` by `height` over the rows of a `data_width` by `data_height`
/// picture, so a size no real picture of a test's weight has can be claimed.
pub fn png_of(width: u32, height: u32, data_width: u32, data_height: u32) -> Vec<u8> {
    let mut header = width.to_be_bytes().to_vec();
    header.extend(height.to_be_bytes());
    header.extend([8, 6, 0, 0, 0]);
    let row = 1 + 4 * data_width as usize;
    let raw = vec![0_u8; row * data_height as usize];
    assert!(raw.len() < 65_535, "the test picture fits one stored block");
    let (mut low, mut high) = (1_u32, 0_u32);
    for byte in &raw {
        low = (low + u32::from(*byte)) % 65_521;
        high = (high + low) % 65_521;
    }
    let mut zlib = vec![0x78, 0x01, 0x01];
    let length = u16::try_from(raw.len()).expect("a small picture");
    zlib.extend(length.to_le_bytes());
    zlib.extend((!length).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend(((high << 16) | low).to_be_bytes());
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend(chunk(b"IHDR", &header));
    bytes.extend(chunk(b"IDAT", &zlib));
    bytes.extend(chunk(b"IEND", &[]));
    bytes
}
