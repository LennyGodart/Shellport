//! A small stand-in for GNU `dlltool`, only for what rustc asks of it:
//!
//! ```text
//! dlltool -d <file.def> -D <name.dll> -l <out.lib> -m i386:x86-64 -f --64
//!         --no-leading-underscore --temp-prefix <prefix>
//! ```
//!
//! GNU dlltool shells out to the GNU assembler, which the Rust GNU toolchain
//! does not ship. This tool writes the same kind of import library directly:
//! one "head" object (import descriptor), one object per imported function
//! (jump thunk, lookup/address table entries, hint/name) and one "tail"
//! object (table terminators and the DLL name). GNU ld orders the `.idata$N`
//! pieces by archive member name, so members are named `<p>h.o`,
//! `<p>sNNNNN.o` and `<p>t.o` to keep each DLL's tables contiguous.

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;

use ar_archive_writer::{write_archive_to_stream, ArchiveKind, NewArchiveMember, DEFAULT_OBJECT_READER};
use object::pe::{IMAGE_REL_AMD64_ADDR32NB, IMAGE_REL_AMD64_REL32};
use object::write::{Object, Relocation, SectionId, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope};

struct Args {
    def: Option<String>,
    dll: Option<String>,
    out: Option<String>,
    prefix: Option<String>,
    machine: String,
}

fn parse_args() -> Args {
    let mut args = Args { def: None, dll: None, out: None, prefix: None, machine: "i386:x86-64".into() };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-d" | "--input-def" => args.def = it.next(),
            "-D" | "--dllname" => args.dll = it.next(),
            "-l" | "--output-lib" => args.out = it.next(),
            "-m" | "--machine" => args.machine = it.next().unwrap_or_default(),
            "--temp-prefix" => args.prefix = it.next(),
            "-f" | "--as-flags" | "--as" | "-S" => {
                it.next();
            }
            "--version" | "-V" => {
                println!("shellport-dlltool {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                if let Some(v) = other.strip_prefix("--temp-prefix=") {
                    args.prefix = Some(v.to_string());
                }
            }
        }
    }
    args
}

#[derive(Debug, Clone, PartialEq)]
struct Export {
    name: String,
    /// The name looked up in the DLL (differs for `a=b` renames).
    import_name: String,
    ordinal: Option<u16>,
    noname: bool,
    data: bool,
}

/// Parses the EXPORTS section of a module-definition file.
fn parse_def(text: &str) -> (Option<String>, Vec<Export>) {
    let mut library = None;
    let mut exports = Vec::new();
    let mut in_exports = false;
    for raw in text.lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("LIBRARY") {
            let rest = line[7..].trim().trim_matches('"');
            if !rest.is_empty() {
                library = Some(rest.split_whitespace().next().unwrap_or(rest).to_string());
            }
            in_exports = false;
            continue;
        }
        if upper.starts_with("EXPORTS") {
            in_exports = true;
            let rest = line[7..].trim();
            if !rest.is_empty() {
                exports.extend(parse_export(rest));
            }
            continue;
        }
        if in_exports {
            exports.extend(parse_export(line));
        }
    }
    (library, exports)
}

fn parse_export(line: &str) -> Option<Export> {
    let mut tokens = line.split_whitespace();
    let first = tokens.next()?.trim_matches('"');
    let (name, import_name) = match first.split_once('=') {
        Some((a, b)) if !b.is_empty() => (a.to_string(), b.to_string()),
        _ => (first.to_string(), first.to_string()),
    };
    let mut e = Export { name, import_name, ordinal: None, noname: false, data: false };
    for t in tokens {
        if let Some(n) = t.strip_prefix('@') {
            e.ordinal = n.parse().ok();
            continue;
        }
        match t.to_ascii_uppercase().as_str() {
            "NONAME" => e.noname = true,
            "DATA" => e.data = true,
            _ => {}
        }
    }
    Some(e)
}

fn new_obj() -> Object<'static> {
    Object::new(BinaryFormat::Coff, Architecture::X86_64, Endianness::Little)
}

fn data_section(obj: &mut Object, name: &str) -> SectionId {
    obj.add_section(Vec::new(), name.as_bytes().to_vec(), SectionKind::Data)
}

fn define(obj: &mut Object, name: &str, section: SectionId, value: u64, global: bool, kind: SymbolKind) -> SymbolId {
    obj.add_symbol(Symbol {
        name: name.as_bytes().to_vec(),
        value,
        size: 0,
        kind,
        scope: if global { SymbolScope::Linkage } else { SymbolScope::Compilation },
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    })
}

fn undefined(obj: &mut Object, name: &str) -> SymbolId {
    obj.add_symbol(Symbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size: 0,
        kind: SymbolKind::Unknown,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    })
}

fn rva(obj: &mut Object, section: SectionId, offset: u64, symbol: SymbolId) -> Result<(), String> {
    obj.add_relocation(
        section,
        Relocation { offset, symbol, addend: 0, flags: RelocationFlags::Coff { typ: IMAGE_REL_AMD64_ADDR32NB } },
    )
    .map_err(|e| e.to_string())
}

/// Import descriptor; its empty `.idata$4/$5` mark where this DLL's tables start.
fn head_object(head_sym: &str, iname_sym: &str) -> Result<Vec<u8>, String> {
    let mut obj = new_obj();
    let idata2 = data_section(&mut obj, ".idata$2");
    let idata4 = data_section(&mut obj, ".idata$4");
    let idata5 = data_section(&mut obj, ".idata$5");
    obj.append_section_data(idata2, &[0u8; 20], 4);
    obj.set_section_data(idata4, Vec::new(), 8);
    obj.set_section_data(idata5, Vec::new(), 8);
    define(&mut obj, head_sym, idata2, 0, true, SymbolKind::Data);
    let hname = define(&mut obj, "hname", idata4, 0, false, SymbolKind::Data);
    let fthunk = define(&mut obj, "fthunk", idata5, 0, false, SymbolKind::Data);
    let iname = undefined(&mut obj, iname_sym);
    rva(&mut obj, idata2, 0, hname)?;
    rva(&mut obj, idata2, 12, iname)?;
    rva(&mut obj, idata2, 16, fthunk)?;
    obj.write().map_err(|e| e.to_string())
}

/// Zero terminators for both tables and the DLL name.
fn tail_object(iname_sym: &str, dll: &str) -> Result<Vec<u8>, String> {
    let mut obj = new_obj();
    let idata4 = data_section(&mut obj, ".idata$4");
    let idata5 = data_section(&mut obj, ".idata$5");
    let idata7 = data_section(&mut obj, ".idata$7");
    obj.append_section_data(idata4, &[0u8; 8], 8);
    obj.append_section_data(idata5, &[0u8; 8], 8);
    let mut name = dll.as_bytes().to_vec();
    name.push(0);
    if name.len() % 2 == 1 {
        name.push(0);
    }
    obj.append_section_data(idata7, &name, 2);
    define(&mut obj, iname_sym, idata7, 0, true, SymbolKind::Data);
    obj.write().map_err(|e| e.to_string())
}

/// Thunk, table entries and hint/name for one imported function or variable.
fn function_object(e: &Export, head_sym: &str, hint: u16) -> Result<Vec<u8>, String> {
    let mut obj = new_obj();
    let idata7 = data_section(&mut obj, ".idata$7");
    let idata5 = data_section(&mut obj, ".idata$5");
    let idata4 = data_section(&mut obj, ".idata$4");
    // pulls the head (and through it the tail) into the link
    obj.append_section_data(idata7, &[0u8; 4], 4);
    let head = undefined(&mut obj, head_sym);
    rva(&mut obj, idata7, 0, head)?;

    let by_ordinal = e.noname && e.ordinal.is_some();
    let entry: Vec<u8> = if by_ordinal {
        let v = 0x8000_0000_0000_0000u64 | e.ordinal.unwrap_or(0) as u64;
        v.to_le_bytes().to_vec()
    } else {
        vec![0u8; 8]
    };
    obj.append_section_data(idata5, &entry, 8);
    obj.append_section_data(idata4, &entry, 8);
    let imp = define(&mut obj, &format!("__imp_{}", e.name), idata5, 0, true, SymbolKind::Data);
    if !by_ordinal {
        let idata6 = data_section(&mut obj, ".idata$6");
        let mut hn = hint.to_le_bytes().to_vec();
        hn.extend_from_slice(e.import_name.as_bytes());
        hn.push(0);
        if hn.len() % 2 == 1 {
            hn.push(0);
        }
        obj.append_section_data(idata6, &hn, 2);
        let id = define(&mut obj, "hintname", idata6, 0, false, SymbolKind::Data);
        rva(&mut obj, idata5, 0, id)?;
        rva(&mut obj, idata4, 0, id)?;
    }
    if !e.data {
        // jmp *__imp_name(%rip); nop; nop
        let text = obj.add_section(Vec::new(), b".text".to_vec(), SectionKind::Text);
        obj.append_section_data(text, &[0xff, 0x25, 0, 0, 0, 0, 0x90, 0x90], 4);
        define(&mut obj, &e.name, text, 0, true, SymbolKind::Text);
        // `object` expects place-relative addends and adds 4 for REL32 itself;
        // -4 leaves the stored (implicit) addend at 0, as the jump needs.
        obj.add_relocation(text, Relocation { offset: 2, symbol: imp, addend: -4, flags: RelocationFlags::Coff { typ: IMAGE_REL_AMD64_REL32 } })
            .map_err(|e| e.to_string())?;
    }
    obj.write().map_err(|e| e.to_string())
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// FNV-1a, used to give every generated library its own symbol names.
fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08x}", h as u32)
}

/// Label used for member and symbol names. Every crate that links a DLL with
/// raw-dylib gets its own import library for it; their head/name symbols
/// must not collide, or the linker keeps only one head and leaves the other
/// libraries' entries outside any import descriptor (like GNU dlltool, the
/// label is derived from the output path, which rustc makes unique).
fn label_for(dll: &str, out_path: &str) -> String {
    format!("{}_{}", sanitize(dll), short_hash(out_path))
}

fn build_library(dll: &str, prefix: &str, exports: &[Export]) -> Result<Vec<u8>, String> {
    let p = sanitize(prefix);
    let head_sym = format!("_head_{p}");
    let iname_sym = format!("{p}_iname");
    let mut members: Vec<NewArchiveMember> = Vec::new();
    members.push(NewArchiveMember::new(head_object(&head_sym, &iname_sym)?, &DEFAULT_OBJECT_READER, format!("{p}h.o")));
    for (i, e) in exports.iter().enumerate() {
        let obj = function_object(e, &head_sym, e.ordinal.unwrap_or(0))?;
        members.push(NewArchiveMember::new(obj, &DEFAULT_OBJECT_READER, format!("{p}s{i:05}.o")));
    }
    members.push(NewArchiveMember::new(tail_object(&iname_sym, dll)?, &DEFAULT_OBJECT_READER, format!("{p}t.o")));
    let mut out = std::io::Cursor::new(Vec::new());
    write_archive_to_stream(&mut out, &members, ArchiveKind::Gnu, false, None).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

fn main() -> ExitCode {
    let args = parse_args();
    if !args.machine.is_empty() && args.machine != "i386:x86-64" {
        eprintln!("shellport-dlltool: only i386:x86-64 is supported (got {})", args.machine);
        return ExitCode::from(1);
    }
    let (Some(def), Some(out)) = (args.def, args.out) else {
        eprintln!("shellport-dlltool: need -d <file.def> and -l <output.lib>");
        return ExitCode::from(1);
    };
    let text = match std::fs::read_to_string(&def) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("shellport-dlltool: cannot read {def}: {e}");
            return ExitCode::from(1);
        }
    };
    let (library, exports) = parse_def(&text);
    let Some(dll) = args.dll.or(library) else {
        eprintln!("shellport-dlltool: no DLL name (-D) given");
        return ExitCode::from(1);
    };
    let _ = args.prefix;
    let prefix = label_for(&dll, &out);
    let bytes = match build_library(&dll, &prefix, &exports) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("shellport-dlltool: {e}");
            return ExitCode::from(1);
        }
    };
    let file = match File::create(&out) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("shellport-dlltool: cannot create {out}: {e}");
            return ExitCode::from(1);
        }
    };
    let mut w = BufWriter::new(file);
    if let Err(e) = std::io::Write::write_all(&mut w, &bytes) {
        eprintln!("shellport-dlltool: writing {out} failed: {e}");
        return ExitCode::from(1);
    }
    if let Ok(dir) = std::env::var("SHELLPORT_DLLTOOL_KEEP") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{}.lib", sanitize(&dll))), &bytes);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::read::archive::ArchiveFile;
    use object::{Object as _, ObjectSymbol};

    #[test]
    fn parses_rustc_def() {
        let def = "LIBRARY ntdll.dll\nEXPORTS\n    NtReadFile\n    Foo @12 NONAME\n    Bar DATA\n";
        let (lib, ex) = parse_def(def);
        assert_eq!(lib.as_deref(), Some("ntdll.dll"));
        assert_eq!(ex.len(), 3);
        assert_eq!(ex[1].ordinal, Some(12));
        assert!(ex[1].noname);
        assert!(ex[2].data);
    }

    #[test]
    fn labels_are_unique_per_output() {
        let a = label_for("kernel32.dll", "C:\\t\\rustcA\\kernel32.dll_imports.lib");
        let b = label_for("kernel32.dll", "C:\\t\\rustcB\\kernel32.dll_imports.lib");
        assert_ne!(a, b);
        assert!(a.starts_with("kernel32_dll_"));
    }

    #[test]
    fn library_layout() {
        let (_, ex) = parse_def("EXPORTS\n  GetTickCount64\n  Var DATA\n  Ord @7 NONAME\n");
        let lib = build_library("kernel32.dll", "kernel32.dll", &ex).unwrap();
        let ar = ArchiveFile::parse(&*lib).unwrap();
        let names: Vec<String> = ar.members().map(|m| String::from_utf8_lossy(m.unwrap().name()).to_string()).collect();
        assert_eq!(names, vec!["kernel32_dllh.o", "kernel32_dlls00000.o", "kernel32_dlls00001.o", "kernel32_dlls00002.o", "kernel32_dllt.o"]);
        let syms: Vec<String> = ar.symbols().unwrap().unwrap().map(|s| String::from_utf8_lossy(s.unwrap().name()).to_string()).collect();
        for want in ["_head_kernel32_dll", "kernel32_dll_iname", "__imp_GetTickCount64", "GetTickCount64", "__imp_Var", "__imp_Ord"] {
            assert!(syms.iter().any(|s| s == want), "missing {want} in {syms:?}");
        }
        // the data import gets no jump thunk
        assert!(!syms.iter().any(|s| s == "Var"));
        // function member contains a REL32 thunk to __imp_ with a zero implicit addend
        let m = ar.members().nth(1).unwrap().unwrap();
        let obj = object::File::parse(m.data(&*lib).unwrap()).unwrap();
        assert!(obj.symbols().any(|s| s.name() == Ok("GetTickCount64")));
        use object::ObjectSection;
        let text = obj.section_by_name(".text").unwrap();
        assert_eq!(text.data().unwrap(), &[0xff, 0x25, 0, 0, 0, 0, 0x90, 0x90]);
        let (off, rel) = text.relocations().next().unwrap();
        assert_eq!(off, 2);
        assert_eq!(rel.flags(), RelocationFlags::Coff { typ: IMAGE_REL_AMD64_REL32 });
    }
}
