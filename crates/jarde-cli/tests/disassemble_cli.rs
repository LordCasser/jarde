//! End-to-end CLI tests for `jarde-cli disassemble`.

use jarde::{
    ArtifactInput, ClassNameQuery, ClassRef, Engine, JvmBytes, OperationOutcome, PhysicalScope,
    task_budget,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_jarde-cli");

const EXIT_COMPLETE: i32 = 0;
const EXIT_USAGE: i32 = 2;
const EXIT_AMBIGUOUS: i32 = 3;
const EXIT_INCOMPLETE: i32 = 4;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempFile(PathBuf);

impl TempFile {
    fn write(ext: &str, bytes: &[u8]) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-disasm-cli-{}-{nonce}-{seq}.{ext}",
            std::process::id()
        ));
        fs::write(&path, bytes).expect("write temp fixture");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc >>= 1;
            crc ^= 0xedb8_8320 & mask;
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in entries {
        let offset = u32::try_from(output.len()).unwrap();
        let crc = crc32(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        output.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        output.extend_from_slice(&20_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&crc.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&name_len.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(name);
        output.extend_from_slice(data);

        directory.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&crc.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&name_len.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u32.to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name);
    }
    let dir_offset = u32::try_from(output.len()).unwrap();
    let dir_size = u32::try_from(directory.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    output.extend_from_slice(&directory);
    output.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&dir_size.to_le_bytes());
    output.extend_from_slice(&dir_offset.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output
}

struct MiniClass {
    cp: Vec<Vec<u8>>,
    next_slot: u16,
    this_class: u16,
    super_class: u16,
    methods: Vec<Vec<u8>>,
}

impl MiniClass {
    fn new(this_name: &[u8]) -> Self {
        let mut b = Self {
            cp: Vec::new(),
            next_slot: 1,
            this_class: 0,
            super_class: 0,
            methods: Vec::new(),
        };
        let t = b.add_utf8(this_name);
        b.this_class = b.add_class(t);
        let o = b.add_utf8(b"java/lang/Object");
        b.super_class = b.add_class(o);
        b
    }

    fn add_utf8(&mut self, bytes: &[u8]) -> u16 {
        let idx = self.next_slot;
        let mut e = Vec::with_capacity(3 + bytes.len());
        e.push(1);
        e.extend_from_slice(&u16::try_from(bytes.len()).unwrap().to_be_bytes());
        e.extend_from_slice(bytes);
        self.cp.push(e);
        self.next_slot += 1;
        idx
    }

    fn add_class(&mut self, name_idx: u16) -> u16 {
        let idx = self.next_slot;
        let mut e = vec![7];
        e.extend_from_slice(&name_idx.to_be_bytes());
        self.cp.push(e);
        self.next_slot += 1;
        idx
    }

    fn add_method(&mut self, flags: u16, name: &[u8], desc: &[u8], code: Option<&[u8]>) {
        let name_i = self.add_utf8(name);
        let desc_i = self.add_utf8(desc);
        let mut attrs = Vec::new();
        if let Some(code_bytes) = code {
            let code_name = self.add_utf8(b"Code");
            let mut body = Vec::new();
            body.extend_from_slice(&2u16.to_be_bytes());
            body.extend_from_slice(&2u16.to_be_bytes());
            body.extend_from_slice(&u32::try_from(code_bytes.len()).unwrap().to_be_bytes());
            body.extend_from_slice(code_bytes);
            body.extend_from_slice(&0u16.to_be_bytes());
            body.extend_from_slice(&0u16.to_be_bytes());
            let mut attr = Vec::new();
            attr.extend_from_slice(&code_name.to_be_bytes());
            attr.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
            attr.extend_from_slice(&body);
            attrs.push(attr);
        }
        let mut m = Vec::new();
        m.extend_from_slice(&flags.to_be_bytes());
        m.extend_from_slice(&name_i.to_be_bytes());
        m.extend_from_slice(&desc_i.to_be_bytes());
        m.extend_from_slice(&u16::try_from(attrs.len()).unwrap().to_be_bytes());
        for a in attrs {
            m.extend_from_slice(&a);
        }
        self.methods.push(m);
    }

    fn build(self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xcafebabe_u32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&52u16.to_be_bytes());
        out.extend_from_slice(&self.next_slot.to_be_bytes());
        for e in self.cp {
            out.extend_from_slice(&e);
        }
        out.extend_from_slice(&0x0021u16.to_be_bytes());
        out.extend_from_slice(&self.this_class.to_be_bytes());
        out.extend_from_slice(&self.super_class.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&u16::try_from(self.methods.len()).unwrap().to_be_bytes());
        for m in self.methods {
            out.extend_from_slice(&m);
        }
        out.extend_from_slice(&0u16.to_be_bytes());
        out
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("run jarde-cli")
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().expect("process terminated by signal")
}

#[test]
fn disassemble_cli_text_json_definition_ambiguity_no_code_and_incomplete() {
    let mut cls = MiniClass::new(b"demo/CliSample");
    cls.add_method(0x0009, b"calc", b"(I)I", Some(&[0x1a, 0x04, 0x60, 0xac]));
    cls.add_method(
        0x0009,
        b"calc",
        b"(Ljava/lang/String;)I",
        Some(&[0x03, 0xac]),
    );
    cls.add_method(0x0401, b"absOnly", b"()V", None);
    cls.add_method(0x0009, b"badOp", b"()V", Some(&[0x00, 0x03, 0xfe, 0xb1]));
    let class_bytes = cls.build();

    let jar = TempFile::write(
        "jar",
        &build_stored_zip(&[(b"demo/CliSample.class", &class_bytes)]),
    );
    let jar_path = jar.path().to_str().unwrap();

    // Library ground truth for calc(I)I
    let engine = Engine::new();
    let snap = engine
        .open(
            ArtifactInput::Path(jar.path().to_path_buf()),
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap();
    let OperationOutcome::Performed(lib_report) = engine
        .disassemble_method(
            &snap,
            &PhysicalScope::SnapshotAll,
            &ClassRef::Name {
                class: ClassNameQuery::dotted("demo.CliSample"),
            },
            &JvmBytes(b"calc".to_vec()),
            Some(&JvmBytes(b"(I)I".to_vec())),
            &mut task_budget(&[]).unwrap(),
        )
        .unwrap()
    else {
        panic!("expected library Performed");
    };

    // 1. Default `--format text` writes report.text verbatim to stdout and bookkeeping to stderr.
    let text_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo.CliSample",
        "--method",
        "calc",
        "--descriptor",
        "(I)I",
    ]);
    assert_eq!(
        exit_code(&text_out),
        EXIT_COMPLETE,
        "{}",
        String::from_utf8_lossy(&text_out.stderr)
    );
    assert_eq!(String::from_utf8(text_out.stdout).unwrap(), lib_report.text);
    let stderr_str = String::from_utf8(text_out.stderr).unwrap();
    assert!(stderr_str.contains("execution.status = \"complete\""));

    // 2. `--format json` returns full OperationOutcome JSON with instructions and text.
    let json_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo/CliSample",
        "--method",
        "calc",
        "--descriptor",
        "(I)I",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&json_out), EXIT_COMPLETE);
    let doc: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(doc["outcome"], "performed");
    assert_eq!(doc["text"], lib_report.text);
    assert_eq!(doc["instructions"].as_array().unwrap().len(), 4);

    // 3. `--class` accepts PhysicalDefinitionId JSON directly.
    let def_json = serde_json::to_string(&lib_report.class).unwrap();
    let def_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        &def_json,
        "--method",
        "calc",
        "--descriptor",
        "(I)I",
    ]);
    assert_eq!(exit_code(&def_out), EXIT_COMPLETE);
    assert_eq!(String::from_utf8(def_out.stdout).unwrap(), lib_report.text);

    // 4. Method overload ambiguity without `--descriptor` -> exit 3 (`EXIT_AMBIGUOUS`)
    let amb_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo.CliSample",
        "--method",
        "calc",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&amb_out), EXIT_AMBIGUOUS);
    let amb_doc: Value = serde_json::from_slice(&amb_out.stdout).unwrap();
    assert_eq!(amb_doc["outcome"], "ambiguous");
    assert_eq!(amb_doc["candidates"].as_array().unwrap().len(), 2);

    // 5. Duplicate class definitions in JAR -> exit 3 (`EXIT_AMBIGUOUS`)
    let dup_jar = TempFile::write(
        "jar",
        &build_stored_zip(&[
            (b"demo/CliSample.class", &class_bytes),
            (b"WEB-INF/classes/demo/CliSample.class", &class_bytes),
        ]),
    );
    let dup_out = run(&[
        "disassemble",
        "--input",
        dup_jar.path().to_str().unwrap(),
        "--class",
        "demo.CliSample",
        "--method",
        "calc",
        "--descriptor",
        "(I)I",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&dup_out), EXIT_AMBIGUOUS);
    let dup_doc: Value = serde_json::from_slice(&dup_out.stdout).unwrap();
    assert_eq!(dup_doc["outcome"], "ambiguous");
    assert_eq!(dup_doc["candidates"].as_array().unwrap().len(), 2);

    // 6. Abstract method (no Code) -> exit 2 (`EXIT_USAGE`), code `classfile_method_has_no_code`
    let no_code_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo.CliSample",
        "--method",
        "absOnly",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&no_code_out), EXIT_USAGE);
    let err_doc: Value = serde_json::from_slice(&no_code_out.stderr).unwrap();
    assert_eq!(err_doc["error"]["code"], "classfile_method_has_no_code");

    // 7. Unknown opcode 0xfe -> exit 4 (`EXIT_INCOMPLETE`) with preserved reliable prefix
    let bad_op_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo.CliSample",
        "--method",
        "badOp",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&bad_op_out), EXIT_INCOMPLETE);
    let bad_doc: Value = serde_json::from_slice(&bad_op_out.stdout).unwrap();
    assert_eq!(bad_doc["outcome"], "performed");
    assert_eq!(bad_doc["instructions"].as_array().unwrap().len(), 2);
    assert_eq!(bad_doc["stopped_at"]["phase"], "instructions");
    assert_eq!(bad_doc["stopped_at"]["bci"], 2);

    // 8. Tight `--budget code_bytes=2` -> exit 4 (`EXIT_INCOMPLETE`) with preserved prefix
    let budget_out = run(&[
        "disassemble",
        "--input",
        jar_path,
        "--class",
        "demo.CliSample",
        "--method",
        "calc",
        "--descriptor",
        "(I)I",
        "--budget",
        "code_bytes=2",
        "--format",
        "json",
    ]);
    assert_eq!(exit_code(&budget_out), EXIT_INCOMPLETE);
    let budget_doc: Value = serde_json::from_slice(&budget_out.stdout).unwrap();
    assert_eq!(budget_doc["outcome"], "performed");
    assert_eq!(budget_doc["instructions"].as_array().unwrap().len(), 2);
    assert_eq!(budget_doc["execution"]["status"], "partial");
}
