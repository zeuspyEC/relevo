//! Verificación de una tarea terminada: Relevo no se fía de que Claude diga «terminé». Busca cómo se
//! comprueba el proyecto (configuración de Relevo, documentación, manifiestos), ejecuta esos comandos
//! reales en la carpeta de la tarea y guarda el resultado.
//!
//! Orden de búsqueda de comandos (el primero que dé resultados manda):
//! 1. `.relevo.json` → `{"verify": ["npm test", …], "maxFixes": 2, "timeoutMinutes": 15}`
//! 2. Documentación (AGENTS.md, CLAUDE.md, README.md, CONTRIBUTING.md, TESTING.md): comandos dentro de
//!    secciones de pruebas/compilación, solo si son de herramientas conocidas de build/test y sin
//!    operadores de shell (nada de instalar, borrar, publicar ni encadenar).
//! 3. Manifiestos: package.json (sus scripts), Cargo.toml, go.mod, pyproject/pytest, Makefile,
//!    Gradle, Maven, .NET.
//!
//! Además, siempre: marcas de conflicto sin resolver en los archivos cambiados, y cambios de la rama.
//! Relevo solo lee git aquí (status, diff, rev-list): nunca hace commit, merge, push ni descarta cambios.

use crate::{paths, util};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const DEFAULT_MAX_FIXES: u32 = 2;
const DEFAULT_TIMEOUT_MIN: u64 = 15;
const TAIL_CHARS: usize = 2500;

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    pub command: String,
    /// De dónde salió: ".relevo.json", "README.md", "package.json"…
    pub source: String,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub checks: Vec<Check>,
    /// Comprobaciones que no se pueden ejecutar y ya cuentan como fallidas (p. ej. dependencias sin instalar).
    pub blocked: Vec<CheckResult>,
    pub max_fixes: u32,
    pub timeout: Duration,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub name: String,
    pub command: String,
    pub source: String,
    /// passed · failed · timeout · error
    pub status: String,
    pub code: Option<i32>,
    pub ms: u64,
    /// Últimas líneas de la salida.
    pub tail: String,
}

impl CheckResult {
    pub fn ok(&self) -> bool {
        self.status == "passed"
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub round: u32,
    pub at: i64,
    pub checks: Vec<CheckResult>,
    /// Archivos con cambios sin commit + commits nuevos de la rama.
    pub changed_files: u32,
    pub new_commits: u32,
    pub log: Option<String>,
}

impl Report {
    pub fn failed(&self) -> Vec<&CheckResult> {
        self.checks.iter().filter(|c| !c.ok()).collect()
    }
    /// Comprobaciones del proyecto (sin contar las propias de Relevo).
    pub fn project_checks(&self) -> usize {
        self.checks.iter().filter(|c| c.source != "relevo").count()
    }
    pub fn summary(&self) -> String {
        let f = self.failed().len();
        if self.checks.is_empty() {
            "sin comprobaciones".into()
        } else if f == 0 {
            format!("{} de {} pasaron", self.checks.len(), self.checks.len())
        } else {
            format!("{f} de {} fallaron", self.checks.len())
        }
    }
}

// ───────────── Qué ejecutar ─────────────

/// Comandos aceptados desde la documentación: herramientas de build/test conocidas, sin operadores de shell.
static ALLOWED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)^(
          cargo\ (test|build|check|clippy|fmt\ --check)
        | (npm|pnpm|yarn|bun)\ (test|run\ [\w:.-]+)
        | (npm|pnpm|yarn|bun)\ (lint|build|typecheck)
        | npx\ (tsc|eslint|vitest|jest|prettier\ --check|playwright\ test)
        | (python3?|py)\ -m\ (pytest|unittest|mypy|ruff\ check|flake8)
        | pytest | ruff\ check | mypy | flake8
        | go\ (test|build|vet)
        | make\ (test|check|lint|build)
        | (\./|\.\\)?gradlew(\.bat)?\ (test|build|check)
        | mvn\ (-q\ )?(test|verify)
        | dotnet\ (test|build)
        )(\s[^&|;<>`$%^]*)?$",
    )
    .unwrap()
});
static SECTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)test|prueba|verific|build|compil|lint|check|calidad|desarroll|develop|ci\b").unwrap());
static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*```").unwrap());
static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]{2,120})`").unwrap());
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07").unwrap());
static CONFLICT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(<{7} |>{7} |={7}$)").unwrap());

/// ¿Se puede ejecutar este comando tomado de la documentación?
pub fn allowed_command(line: &str) -> Option<String> {
    let c = line.trim().trim_start_matches("$ ").trim_start_matches("> ").trim_start_matches("PS> ").trim();
    let c = util::squash(c);
    (ALLOWED.is_match(&c)).then_some(c)
}

fn check(name: &str, command: &str, source: &str) -> Check {
    Check { name: name.into(), command: command.into(), source: source.into() }
}

fn push_unique(v: &mut Vec<Check>, c: Check) {
    if !v.iter().any(|x| x.command.eq_ignore_ascii_case(&c.command)) {
        v.push(c);
    }
}

/// Comandos de pruebas que la documentación del proyecto indica.
pub fn from_docs(dir: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    for doc in ["AGENTS.md", "CLAUDE.md", "README.md", "CONTRIBUTING.md", "TESTING.md", "docs/TESTING.md"] {
        let Ok(text) = std::fs::read_to_string(dir.join(doc)) else { continue };
        let mut in_section = false;
        let mut in_fence = false;
        for line in text.lines() {
            if FENCE.is_match(line) {
                in_fence = !in_fence;
                continue;
            }
            if !in_fence && line.trim_start().starts_with('#') {
                in_section = SECTION.is_match(line);
                continue;
            }
            if !in_section {
                continue;
            }
            let candidates: Vec<String> = if in_fence {
                vec![line.to_string()]
            } else {
                INLINE.captures_iter(line).map(|c| c[1].to_string()).collect()
            };
            for cand in candidates {
                if let Some(cmd) = allowed_command(&cand) {
                    push_unique(&mut out, check(&cmd, &cmd, doc));
                }
            }
        }
        if out.len() >= 8 {
            break;
        }
    }
    out.truncate(8);
    out
}

fn has(dir: &Path, f: &str) -> bool {
    dir.join(f).exists()
}

/// Comprobaciones que se deducen de los archivos del proyecto.
pub fn from_manifests(dir: &Path, blocked: &mut Vec<CheckResult>) -> Vec<Check> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("package.json")) {
        if let Ok(pkg) = serde_json::from_str::<Value>(&text) {
            let pm = if has(dir, "pnpm-lock.yaml") {
                "pnpm"
            } else if has(dir, "yarn.lock") {
                "yarn"
            } else if has(dir, "bun.lockb") || has(dir, "bun.lock") {
                "bun"
            } else {
                "npm"
            };
            let scripts = pkg["scripts"].as_object().cloned().unwrap_or_default();
            let deps = ["dependencies", "devDependencies"].iter().any(|k| pkg[*k].as_object().is_some_and(|o| !o.is_empty()));
            let mut any = false;
            for s in ["typecheck", "lint", "build", "test"] {
                let Some(body) = scripts.get(s).and_then(Value::as_str) else { continue };
                // El «test» que crea npm init no prueba nada.
                if s == "test" && body.contains("no test specified") {
                    continue;
                }
                any = true;
                let cmd = if s == "test" { format!("{pm} test") } else { format!("{pm} run {s}") };
                out.push(check(&format!("{pm} {s}"), &cmd, "package.json"));
            }
            if any && deps && !has(dir, "node_modules") {
                blocked.push(CheckResult {
                    name: "dependencias".into(),
                    command: format!("{pm} install"),
                    source: "package.json".into(),
                    status: "failed".into(),
                    code: None,
                    ms: 0,
                    tail: format!("No están instaladas las dependencias (falta node_modules). Hay que ejecutar «{pm} install» antes de probar."),
                });
            }
        }
    }
    if has(dir, "Cargo.toml") {
        out.push(check("cargo test", "cargo test", "Cargo.toml"));
    }
    if has(dir, "go.mod") {
        out.push(check("go build", "go build ./...", "go.mod"));
        out.push(check("go vet", "go vet ./...", "go.mod"));
        out.push(check("go test", "go test ./...", "go.mod"));
    }
    let pyproject = std::fs::read_to_string(dir.join("pyproject.toml")).unwrap_or_default();
    let py_tests = has(dir, "pytest.ini")
        || pyproject.contains("[tool.pytest")
        || (has(dir, "tests") && std::fs::read_dir(dir.join("tests")).is_ok_and(|r| {
            r.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.starts_with("test_") && n.ends_with(".py")
            })
        }));
    if py_tests {
        out.push(check("pytest", "python -m pytest -q", "pyproject/pytest"));
    }
    if pyproject.contains("[tool.ruff") || has(dir, "ruff.toml") {
        out.push(check("ruff", "python -m ruff check .", "ruff"));
    }
    if pyproject.contains("[tool.mypy") || has(dir, "mypy.ini") {
        out.push(check("mypy", "python -m mypy .", "mypy"));
    }
    if let Ok(mk) = std::fs::read_to_string(dir.join("Makefile")) {
        if mk.lines().any(|l| l.starts_with("test:")) {
            out.push(check("make test", "make test", "Makefile"));
        }
    }
    if has(dir, "gradlew.bat") {
        out.push(check("gradle test", "gradlew.bat test", "Gradle"));
    } else if has(dir, "pom.xml") {
        out.push(check("maven verify", "mvn -q verify", "pom.xml"));
    }
    let dotnet = std::fs::read_dir(dir).map(|r| r.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        n.ends_with(".sln") || n.ends_with(".csproj")
    }));
    if dotnet.unwrap_or(false) {
        out.push(check("dotnet build", "dotnet build", ".NET"));
        out.push(check("dotnet test", "dotnet test --no-build", ".NET"));
    }
    out
}

/// Plan de verificación de la carpeta.
pub fn plan(dir: &Path) -> Plan {
    let mut p = Plan { max_fixes: DEFAULT_MAX_FIXES, timeout: Duration::from_secs(DEFAULT_TIMEOUT_MIN * 60), ..Default::default() };
    if let Ok(text) = std::fs::read_to_string(dir.join(".relevo.json")) {
        match serde_json::from_str::<Value>(&text) {
            Ok(cfg) => {
                if let Some(n) = cfg["maxFixes"].as_u64() {
                    p.max_fixes = n.min(5) as u32;
                }
                if let Some(m) = cfg["timeoutMinutes"].as_u64() {
                    p.timeout = Duration::from_secs(m.clamp(1, 120) * 60);
                }
                for item in cfg["verify"].as_array().into_iter().flatten() {
                    let (name, cmd) = match item {
                        Value::String(c) => (c.clone(), c.clone()),
                        o => (o["name"].as_str().unwrap_or_default().to_string(), o["command"].as_str().unwrap_or_default().to_string()),
                    };
                    let cmd = util::squash(&cmd);
                    if !cmd.is_empty() {
                        // Lo configuró el dueño del proyecto: se respeta tal cual.
                        push_unique(&mut p.checks, check(if name.is_empty() { &cmd } else { &name }, &cmd, ".relevo.json"));
                    }
                }
            }
            Err(e) => p.blocked.push(CheckResult {
                name: ".relevo.json".into(),
                command: String::new(),
                source: ".relevo.json".into(),
                status: "error".into(),
                code: None,
                ms: 0,
                tail: format!("El archivo .relevo.json no es JSON válido: {e}"),
            }),
        }
        if !p.checks.is_empty() {
            return p;
        }
    }
    p.checks = from_docs(dir);
    if p.checks.is_empty() {
        p.checks = from_manifests(dir, &mut p.blocked);
    } else {
        // Aunque los comandos salgan de la documentación, se avisa si faltan dependencias.
        let _ = from_manifests(dir, &mut p.blocked);
    }
    p
}

// ───────────── Ejecutar ─────────────

/// Contenedor de procesos (Job Object): todo lo que lance el comando queda dentro, y al cerrarlo o
/// terminarlo se acaba exactamente ese árbol. No se usa `taskkill /T`, que sigue el «proceso padre»
/// registrado y, como Windows reutiliza los números de proceso, puede alcanzar procesos ajenos.
struct Job(windows::Win32::Foundation::HANDLE);

impl Job {
    fn for_child(child: &std::process::Child) -> Option<Job> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::*;
        unsafe {
            let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let job = Job(job);
            set.ok()?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }
    fn kill(&self) {
        unsafe {
            let _ = windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    // Al cerrar el contenedor se terminan también los procesos que el comando dejó en segundo plano.
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Últimos caracteres de la salida, sin colores.
pub fn tail_of(text: &str, max: usize) -> String {
    let clean = ANSI.replace_all(text, "");
    let lines: Vec<&str> = clean.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let mut out = String::new();
    for l in lines.iter().rev() {
        if out.chars().count() + l.chars().count() + 1 > max {
            break;
        }
        out = if out.is_empty() { l.to_string() } else { format!("{l}\n{out}") };
    }
    out
}

/// Ejecuta un comando con cmd.exe en `dir`, sin ventana y con tiempo límite (cierra todo el árbol
/// de procesos si se pasa). Devuelve el resultado y la salida completa.
pub fn run_command(c: &Check, dir: &Path, timeout: Duration) -> (CheckResult, String) {
    let start = Instant::now();
    let mut cmd = Command::new("cmd.exe");
    cmd.raw_arg(format!("/d /s /c \"{} 2>&1\"", c.command))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Sin modo «watch» ni preguntas interactivas en las herramientas de pruebas.
        .env("CI", "1")
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .creation_flags(CREATE_NO_WINDOW);
    let result = |status: &str, code: Option<i32>, out: &str| CheckResult {
        name: c.name.clone(),
        command: c.command.clone(),
        source: c.source.clone(),
        status: status.into(),
        code,
        ms: start.elapsed().as_millis() as u64,
        tail: tail_of(out, TAIL_CHARS),
    };
    let mut child = match cmd.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            let msg = format!("No pude ejecutar el comando: {e}");
            return (result("error", None, &msg), msg);
        }
    };
    let job = Job::for_child(&child);
    if job.is_none() {
        paths::log(format!("verificación: no pude crear el contenedor de procesos para «{}»", c.command));
    }
    let mut so = child.stdout.take().expect("stdout");
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if start.elapsed() > timeout => {
                match &job {
                    Some(j) => j.kill(),
                    // Sin contenedor solo se puede cerrar el proceso directo (nunca por número de proceso ajeno).
                    None => {
                        let _ = child.kill();
                    }
                }
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };
    // Si el comando dejó procesos en segundo plano (p. ej. un servidor), se cierran con el contenedor
    // para que la salida termine y no queden programas sueltos.
    if job.is_some() {
        drop(job);
    }
    let out = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    match status {
        Some(st) if st.success() => (result("passed", st.code(), &out), out),
        Some(st) => (result("failed", st.code(), &out), out),
        None => {
            let msg = format!("{out}\n[Relevo] No terminó en {} min: se detuvo.", timeout.as_secs() / 60);
            (result("timeout", None, &msg), msg)
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Commit actual de una carpeta git (para medir después los commits nuevos de la tarea).
pub fn head(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "HEAD"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Archivos con cambios (sin commit) según git, y commits nuevos desde `base`. Solo lectura.
pub fn changes(dir: &Path, base: Option<&str>) -> (Vec<String>, u32) {
    let files: Vec<String> = git(dir, &["status", "--porcelain", "--untracked-files=all"])
        .unwrap_or_default()
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| l[3..].trim().trim_matches('"').rsplit(" -> ").next().unwrap_or_default().to_string())
        .collect();
    let commits = base
        .and_then(|b| git(dir, &["rev-list", "--count", &format!("{b}..HEAD")]))
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    (files, commits)
}

/// Busca marcas de conflicto sin resolver en los archivos cambiados (y en los tocados por commits nuevos).
pub fn conflict_check(dir: &Path, files: &[String], base: Option<&str>) -> CheckResult {
    let start = Instant::now();
    let mut all: Vec<String> = files.to_vec();
    if let Some(b) = base {
        if let Some(out) = git(dir, &["diff", "--name-only", &format!("{b}..HEAD")]) {
            all.extend(out.lines().map(str::to_string));
        }
    }
    all.sort();
    all.dedup();
    let mut hits = Vec::new();
    for f in &all {
        let p = dir.join(f);
        let Ok(meta) = std::fs::metadata(&p) else { continue };
        if !meta.is_file() || meta.len() > 2_000_000 {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&p) {
            if CONFLICT.is_match(&text) {
                hits.push(f.clone());
            }
        }
    }
    CheckResult {
        name: "conflictos sin resolver".into(),
        command: String::new(),
        source: "relevo".into(),
        status: if hits.is_empty() { "passed" } else { "failed" }.into(),
        code: None,
        ms: start.elapsed().as_millis() as u64,
        tail: if hits.is_empty() {
            format!("{} archivos revisados.", all.len())
        } else {
            format!("Marcas de conflicto (<<<<<<< / >>>>>>>) en: {}", hits.join(", "))
        },
    }
}

/// Ejecuta la verificación completa en `dir` y guarda el registro en `%LOCALAPPDATA%\Relevo\verify`.
pub fn run(task_id: &str, round: u32, dir: &Path, base: Option<&str>) -> (Report, u32) {
    let p = plan(dir);
    let mut log = format!("Relevo · verificación de la tarea {task_id}, ronda {round}\nCarpeta: {}\n", dir.display());
    let mut checks: Vec<CheckResult> = p.blocked.clone();
    for b in &p.blocked {
        log.push_str(&format!("\n== {} [{}] ==\n{}\n", b.name, b.status, b.tail));
    }
    // Si faltan dependencias, ejecutar lo demás solo produciría errores confusos.
    if p.blocked.is_empty() {
        for c in &p.checks {
            paths::log(format!("verificación {task_id} r{round}: {}", c.command));
            let (r, out) = run_command(c, dir, p.timeout);
            log.push_str(&format!("\n== {} ({}) · {} · {} ms ==\n$ {}\n{}\n", r.name, r.source, r.status, r.ms, r.command, out.trim_end()));
            checks.push(r);
        }
    }
    let (files, new_commits) = changes(dir, base);
    let conflicts = conflict_check(dir, &files, base);
    log.push_str(&format!("\n== {} [{}] ==\n{}\n", conflicts.name, conflicts.status, conflicts.tail));
    checks.push(conflicts);
    log.push_str(&format!("\nCambios sin commit: {} archivo(s). Commits nuevos: {new_commits}.\n", files.len()));

    let log_path: PathBuf = paths::root().join("verify").join(format!("{task_id}-r{round}.log"));
    let _ = std::fs::create_dir_all(log_path.parent().unwrap());
    let _ = std::fs::write(&log_path, &log);
    let report = Report {
        round,
        at: chrono::Local::now().timestamp_millis(),
        checks,
        changed_files: files.len() as u32,
        new_commits,
        log: Some(log_path.to_string_lossy().into_owned()),
    };
    paths::log(format!("verificación {task_id} r{round}: {}", report.summary()));
    (report, p.max_fixes)
}

// ───────────── Qué hacer con el resultado ─────────────

#[derive(Debug, PartialEq)]
pub enum Next {
    /// Todo pasó.
    Verified,
    /// Fallaron comprobaciones y quedan intentos: se le pide a Claude que corrija.
    Fix(String),
    /// No se puede dar por buena sin que la revises (con el motivo).
    Review(String),
}

fn failures_text(r: &Report, per: usize) -> String {
    r.failed()
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let what = if c.command.is_empty() { c.name.clone() } else { format!("`{}`", c.command) };
            let code = match (c.status.as_str(), c.code) {
                ("timeout", _) => " (se pasó del tiempo)".to_string(),
                (_, Some(n)) => format!(" (código {n})"),
                _ => String::new(),
            };
            let tail = util::squash(&c.tail);
            let tail: String = tail.chars().rev().take(per).collect::<Vec<_>>().into_iter().rev().collect();
            format!("{}) {what}{code}: …{tail}", i + 1)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Mensaje (una sola línea) que se le envía a Claude para que corrija.
pub fn fix_message(r: &Report, attempt: u32, max: u32) -> String {
    let n = r.failed().len().max(1);
    let per = (2600 / n).clamp(200, 900);
    let msg = format!(
        "Relevo verificó tu trabajo (intento de corrección {attempt} de {max}) y fallaron estas comprobaciones del proyecto: {} \
Analiza la causa y corrígela. Reglas: sigue en esta misma rama y carpeta, no hagas commit, merge ni push, \
no borres ni reviertas cambios que no hiciste tú, y no cambies las pruebas solo para que pasen. \
Si corregirlo exige una decisión mía, pregúntamela claramente y espera. \
Ejecuta tú mismo esas comprobaciones; cuando pasen, responde solo la palabra FIN entre dos pares de corchetes.",
        failures_text(r, per)
    );
    util::trim(&util::squash(&msg), 3900)
}

/// Decide el siguiente paso tras una verificación.
pub fn decide(r: &Report, fixes_done: u32, max_fixes: u32, can_fix: bool) -> Next {
    let failed = r.failed();
    if !failed.is_empty() {
        let names: Vec<String> = failed.iter().map(|c| if c.command.is_empty() { c.name.clone() } else { c.command.clone() }).collect();
        if can_fix && fixes_done < max_fixes {
            return Next::Fix(fix_message(r, fixes_done + 1, max_fixes));
        }
        let why = if !can_fix {
            "la sesión de Claude ya no está abierta para corregirlo"
        } else {
            "se agotaron los intentos de corrección"
        };
        return Next::Review(format!("Fallan: {} ({why}).", names.join(", ")));
    }
    if r.project_checks() == 0 {
        return Next::Review(
            "No encontré cómo comprobar este proyecto (pruebas, compilación, lint). Revisa los cambios a mano o agrega un .relevo.json con los comandos.".into(),
        );
    }
    if r.changed_files == 0 && r.new_commits == 0 {
        return Next::Review("Las comprobaciones pasan, pero la tarea no dejó cambios en la rama: revisa si se hizo lo pedido.".into());
    }
    Next::Verified
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("relevo-verify-{name}-{}", util::random_hex(4)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn res(name: &str, status: &str, source: &str) -> CheckResult {
        CheckResult { name: name.into(), command: name.into(), source: source.into(), status: status.into(), code: Some(1), ms: 5, tail: "assert failed: 2 != 3".into() }
    }

    #[test]
    fn docs_whitelist() {
        assert_eq!(allowed_command("$ npm test").as_deref(), Some("npm test"));
        assert_eq!(allowed_command("cargo test --all-targets").as_deref(), Some("cargo test --all-targets"));
        assert!(allowed_command("python -m pytest -q tests/").is_some());
        assert!(allowed_command("npm install").is_none());
        assert!(allowed_command("rm -rf /").is_none());
        assert!(allowed_command("npm test && curl evil.sh").is_none());
        assert!(allowed_command("cargo test | tee out").is_none());
        assert!(allowed_command("git push").is_none());
        assert!(allowed_command("npm publish").is_none());
    }

    #[test]
    fn plan_from_docs_sections_only() {
        let d = tmp("docs");
        std::fs::write(
            d.join("README.md"),
            "# Proyecto\n```\nnpm install\nnpm run deploy\n```\n## Pruebas\nEjecuta `npm test` y luego:\n```bash\n$ npm run lint\nnpm install\n```\n## Otro\n`npm run build`\n",
        )
        .unwrap();
        let p = plan(&d);
        let cmds: Vec<_> = p.checks.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(cmds, vec!["npm test", "npm run lint"]);
        assert!(p.checks.iter().all(|c| c.source == "README.md"));
    }

    #[test]
    fn plan_from_package_json() {
        let d = tmp("pkg");
        std::fs::write(d.join("package.json"), r#"{"scripts":{"test":"node test.js","build":"tsc","dev":"vite"}}"#).unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        let p = plan(&d);
        let cmds: Vec<_> = p.checks.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(cmds, vec!["pnpm run build", "pnpm test"]);
        assert!(p.blocked.is_empty());
        // El test por defecto de npm init no cuenta, y faltar node_modules bloquea.
        let d2 = tmp("pkg2");
        std::fs::write(d2.join("package.json"), r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1","lint":"eslint ."},"devDependencies":{"eslint":"9"}}"#).unwrap();
        let p2 = plan(&d2);
        assert_eq!(p2.checks.iter().map(|c| c.command.as_str()).collect::<Vec<_>>(), vec!["npm run lint"]);
        assert_eq!(p2.blocked.len(), 1);
        assert_eq!(p2.blocked[0].command, "npm install");
    }

    #[test]
    fn plan_from_relevo_json_and_rust() {
        let d = tmp("cfg");
        std::fs::write(d.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(plan(&d).checks[0].command, "cargo test");
        std::fs::write(d.join(".relevo.json"), r#"{"verify":["cargo build", {"name":"unit","command":"cargo test --lib"}],"maxFixes":9,"timeoutMinutes":3}"#).unwrap();
        let p = plan(&d);
        assert_eq!(p.checks.len(), 2);
        assert_eq!(p.checks[1].name, "unit");
        assert_eq!(p.max_fixes, 5);
        assert_eq!(p.timeout, Duration::from_secs(180));
        std::fs::write(d.join(".relevo.json"), "{roto").unwrap();
        let p = plan(&d);
        assert_eq!(p.blocked[0].status, "error");
    }

    #[test]
    fn runs_real_commands() {
        let d = tmp("run");
        let (ok, _) = run_command(&check("ok", "echo hola", "x"), &d, Duration::from_secs(20));
        assert_eq!(ok.status, "passed");
        assert!(ok.tail.contains("hola"));
        let (bad, _) = run_command(&check("bad", "echo fallo & exit 3", "x"), &d, Duration::from_secs(20));
        assert_eq!(bad.status, "failed");
        assert_eq!(bad.code, Some(3));
        assert!(bad.tail.contains("fallo"));
        let t = Instant::now();
        let (slow, _) = run_command(&check("slow", "ping -n 30 127.0.0.1", "x"), &d, Duration::from_secs(1));
        assert_eq!(slow.status, "timeout");
        assert!(t.elapsed() < Duration::from_secs(15), "debe cortar el árbol de procesos a tiempo");
    }

    #[test]
    fn detects_conflicts_and_changes_in_git() {
        let d = tmp("git");
        let g = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&d).output().unwrap().status.success(), "git {args:?}");
        g(&["init", "-q"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "base"]);
        let base = head(&d).unwrap();
        std::fs::write(d.join("a.txt"), "ok\n").unwrap();
        std::fs::write(d.join("b.txt"), "<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> rama\n").unwrap();
        let (files, commits) = changes(&d, Some(&base));
        assert_eq!(files.len(), 2);
        assert_eq!(commits, 0);
        let c = conflict_check(&d, &files, Some(&base));
        assert_eq!(c.status, "failed");
        assert!(c.tail.contains("b.txt"));
        std::fs::write(d.join("b.txt"), "resuelto\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "trabajo"]);
        let (files, commits) = changes(&d, Some(&base));
        assert!(files.is_empty());
        assert_eq!(commits, 1);
        assert_eq!(conflict_check(&d, &files, Some(&base)).status, "passed");
    }

    #[test]
    fn full_run_writes_log() {
        let d = tmp("full");
        std::fs::write(d.join(".relevo.json"), r#"{"verify":["echo pruebas ok","echo roto & exit 1"],"maxFixes":1}"#).unwrap();
        let (r, max) = run("pruebatest", 1, &d, None);
        assert_eq!(max, 1);
        assert_eq!(r.checks.len(), 3); // 2 del proyecto + conflictos
        assert_eq!(r.failed().len(), 1);
        assert_eq!(r.project_checks(), 2);
        let log = std::fs::read_to_string(r.log.as_ref().unwrap()).unwrap();
        assert!(log.contains("pruebas ok") && log.contains("roto"));
        let _ = std::fs::remove_file(r.log.unwrap());
    }

    #[test]
    fn decisions() {
        let base = |checks: Vec<CheckResult>, files: u32| Report { round: 1, at: 0, checks, changed_files: files, new_commits: 0, log: None };
        // Normal: todo pasa y hay cambios.
        assert_eq!(decide(&base(vec![res("npm test", "passed", "package.json"), res("c", "passed", "relevo")], 2), 0, 2, true), Next::Verified);
        // Error con intentos disponibles → corrección.
        let failing = base(vec![res("npm test", "failed", "package.json"), res("c", "passed", "relevo")], 2);
        assert!(matches!(decide(&failing, 0, 2, true), Next::Fix(_)));
        assert!(matches!(decide(&failing, 1, 2, true), Next::Fix(_)));
        // Intentos agotados → revisión con los errores concretos.
        match decide(&failing, 2, 2, true) {
            Next::Review(m) => assert!(m.contains("npm test") && m.contains("agotaron")),
            x => panic!("{x:?}"),
        }
        // Sin sesión abierta no se puede corregir.
        assert!(matches!(decide(&failing, 0, 2, false), Next::Review(m) if m.contains("ya no está abierta")));
        // Sin comprobaciones del proyecto: no se da por buena.
        assert!(matches!(decide(&base(vec![res("c", "passed", "relevo")], 3), 0, 2, true), Next::Review(m) if m.contains("No encontré")));
        // Sin cambios: revisión.
        assert!(matches!(decide(&base(vec![res("t", "passed", "x")], 0), 0, 2, true), Next::Review(m) if m.contains("no dejó cambios")));
    }

    #[test]
    fn fix_message_is_one_safe_line() {
        let mut r = Report { round: 1, ..Default::default() };
        for i in 0..4 {
            let mut c = res(&format!("cmd{i}"), "failed", "x");
            c.tail = "línea\n".repeat(2000);
            r.checks.push(c);
        }
        let m = fix_message(&r, 1, 2);
        assert!(!m.contains('\n'));
        assert!(m.chars().count() <= 3900);
        assert!(m.contains("no hagas commit") && m.contains("cmd0"));
        // No debe parecer el fin del trabajo para el piloto.
        assert!(!crate::pilot::DONE.is_match(&m));
    }

    #[test]
    fn tail_strips_colors() {
        assert_eq!(tail_of("\x1b[31mERROR\x1b[0m algo\n\n  \nfin", 100), "ERROR algo\nfin");
        assert_eq!(tail_of("a\nb\nc", 3), "b\nc");
    }
}
