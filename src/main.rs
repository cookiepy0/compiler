mod cave;
mod cpu;
mod elf;
mod scan;
mod translate;
mod translate_ext;
mod extra_quick;
mod extra_moves;
mod extra_blend;
mod extra_int;
mod extra_gpr;
mod extra_crypto;
mod util;

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};

static TEMP_ID: AtomicUsize = AtomicUsize::new(0);

struct Options {
    files: Vec<PathBuf>,
    output: Option<PathBuf>,
    inplace: bool,
    dry_run: bool,
    scan: bool,
    force: bool,
}

struct Analysis {
    data: Vec<u8>,
    info: elf::ElfInfo,
    scan: scan::Scan,
    translations: Vec<translate::Translation>,
    level: u8,
}

fn usage() {
    println!(
        "RT Patcher — traduz AVX VEX.128 para SSE e verifica ELF x86-64\n\
         \n\
         Uso: rt-patcher [opções] ARQUIVO...\n\
         \n\
         Opções:\n\
           -o, --output CAMINHO  gravar cópia em CAMINHO (um arquivo de entrada)\n\
           --inplace             alterar no lugar, salvando backup .bak\n\
           --dry-run             analisar sem gravar\n\
           --no-scan             pular o decoder de segurança (não recomendado)\n\
           --force               ignorar instruções incompatíveis (risco de SIGILL)\n\
           --level N             simular nível de CPU 0..4 (ou RT_PATCHER_LEVEL)\n\
           -h, --help            mostrar esta ajuda\n\
           -V, --version         mostrar versão"
    );
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut args = env::args().skip(1);
    let mut files = Vec::new();
    let mut output = None;
    let mut inplace = false;
    let mut dry_run = false;
    let mut do_scan = true;
    let mut force = false;
    let mut forced_level = env::var("RT_PATCHER_LEVEL")
        .ok()
        .map(|s| parse_level(&s))
        .transpose()?;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "-V" | "--version" => {
                println!("rt-patcher {}", env!("CARGO_PKG_VERSION"));
                process::exit(0);
            }
            "-o" | "--output" => {
                let value = args.next().ok_or("--output exige um caminho")?;
                output = Some(PathBuf::from(value));
            }
            "--level" => {
                let value = args.next().ok_or("--level exige um valor entre 0 e 4")?;
                forced_level = Some(parse_level(&value)?);
            }
            "--inplace" => inplace = true,
            "--dry-run" | "--analisar" => dry_run = true,
            "--no-scan" => do_scan = false,
            "--force" => force = true,
            "--" => {
                files.extend(args.by_ref().map(PathBuf::from));
                break;
            }
            _ if arg.starts_with('-') => return Err(format!("opção desconhecida: {arg}")),
            _ => files.push(PathBuf::from(arg)),
        }
    }

    if let Some(level) = forced_level {
        cpu::set_forced_level(Some(level));
    }
    if files.is_empty() {
        return Err("informe ao menos um arquivo ELF".to_string());
    }
    if output.is_some() && files.len() != 1 {
        return Err("--output exige exatamente um arquivo de entrada".to_string());
    }
    if output.is_some() && inplace {
        return Err("--output e --inplace são incompatíveis".to_string());
    }
    Ok(Some(Options {
        files,
        output,
        inplace,
        dry_run,
        scan: do_scan,
        force,
    }))
}

fn parse_level(value: &str) -> Result<u8, String> {
    let level = value
        .parse::<u8>()
        .map_err(|_| format!("nível inválido: {value} (use 0..4)"))?;
    if level > 4 {
        return Err(format!("nível inválido: {value} (use 0..4)"));
    }
    Ok(level)
}

fn default_output(src: &Path) -> PathBuf {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy();
    let extension = src.extension().map(|e| e.to_string_lossy());
    for n in 1..100 {
        let suffix = if n == 1 {
            "-cpu".to_string()
        } else {
            format!("-cpu{n}")
        };
        let name = match &extension {
            Some(ext) => format!("{stem}{suffix}.{ext}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = src.with_file_name(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    src.with_file_name(format!("{stem}-cpu"))
}

fn temp_path(parent: &Path) -> PathBuf {
    let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".rt-patcher-{}-{id}.tmp", process::id()))
}

fn create_temp(data: &[u8], mode: u32, parent: &Path) -> Result<PathBuf, String> {
    let temp = temp_path(parent);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| format!("não foi possível criar arquivo temporário: {e}"))?;
    let result = file
        .write_all(data)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::set_permissions(&temp, fs::Permissions::from_mode(mode & 0o7777)));
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(format!("falha gravando temporário: {error}"));
    }
    Ok(temp)
}

fn commit_temp(temp: &Path, path: &Path, force: bool) -> Result<(), String> {
    if force {
        fs::rename(temp, path)
            .map_err(|e| format!("não foi possível gravar {}: {e}", path.display()))
    } else {
        fs::hard_link(temp, path)
            .map_err(|e| format!("não foi possível gravar {}: {e}", path.display()))?;
        fs::remove_file(temp).map_err(|e| format!("não foi possível remover temporário: {e}"))
    }
}

fn analyze(path: &Path, do_scan: bool) -> Result<Analysis, String> {
    let data =
        fs::read(path).map_err(|e| format!("não foi possível ler {}: {e}", path.display()))?;
    let info = elf::parse_elf(&data, &path.display().to_string())?;
    let level = cpu::host_isa_level();
    let scan = if do_scan {
        let mut translations = Vec::new();
        let scan = scan::scan_elf_with(&data, &info, level, |insn| {
            match translate::plan_one(&data, &info, insn) {
                Ok(Some(plan)) if plan.orig_len == insn.len => {
                    translations.push(plan);
                    true
                }
                other => {
                    if std::env::var_os("RT_DEBUG_TRANSLATE").is_some() {
                        eprintln!(
                            "TRANSLATE DEBUG {:#x} {}: {:?}",
                            insn.addr,
                            insn.mnemonic,
                            other
                                .map(|o| o.map(|p| (p.orig_len, p.legacy_mnemonic)))
                                .map_err(|e| e)
                        );
                    }
                    false
                }
            }
        });
        if !scan.scanned {
            translations.clear();
        } else if !translations.is_empty() {
            if translations.iter().any(|plan| plan.vector_ext) {
                translate::sync_old_vex_translations(&mut translations)?;
            }
            translate_ext::merge_short_sites(&data, &info, &mut translations)?;
        }
        return Ok(Analysis {
            data,
            info,
            scan,
            translations,
            level,
        });
    } else {
        scan::Scan {
            reason: "scan pulado (--no-scan)".to_string(),
            ..Default::default()
        }
    };
    Ok(Analysis {
        data,
        info,
        scan,
        translations: Vec::new(),
        level,
    })
}

fn report(
    path: &Path,
    data_size: usize,
    info: &elf::ElfInfo,
    scan: &scan::Scan,
    level: u8,
    translated_count: usize,
) {
    println!("Arquivo: {} ({data_size} bytes)", path.display());
    match (info.isa_needed_mask(), info.isa_needed_level()) {
        (Some(mask), Some(needed)) => println!(
            "  ISA exigido pelo binário : {} (mask={mask:#b})",
            util::level_name(needed)
        ),
        _ => println!("  ISA exigido pelo binário : (a nota não define ISA needed)"),
    }
    println!("  Nível da CPU             : {}", util::level_name(level));
    if scan.scanned {
        println!("  Instruções escaneadas    : {}", scan.total);
        if translated_count > 0 {
            println!("  Instruções traduzidas    : {translated_count}");
        }
        if scan.unsupported.is_empty() {
            println!("  Instruções incompatíveis : nenhuma");
        } else {
            println!("  Instruções incompatíveis :");
            for (name, entry) in &scan.unsupported {
                println!(
                    "      {name} ×{} ({}{}) — {}",
                    entry.count,
                    entry
                        .feature
                        .as_deref()
                        .map(|f| format!("requer {f}; nível ISA mínimo "))
                        .unwrap_or_default(),
                    util::level_name(entry.need),
                    entry.example
                );
            }
        }
    } else {
        println!(
            "  Scan de instruções       : não realizado ({})",
            scan.reason
        );
    }
}

fn patch_one(path: &Path, options: &Options) -> Result<bool, String> {
    let mut analysis = analyze(path, options.scan)?;
    let Analysis {
        data,
        info,
        scan,
        ref mut translations,
        level,
    } = &mut analysis;
    report(path, data.len(), info, scan, *level, translations.len());

    translations.sort_by_key(|plan| plan.offset);
    if !translations.is_empty() {
        for plan in translations.iter() {
            println!(
                "      {} → {} em {:#x}",
                plan.mnemonic, plan.legacy_mnemonic, plan.addr
            );
        }
    }

    if options.dry_run {
        return Ok(!scan.unsupported.is_empty());
    }
    if !scan.unsupported.is_empty() && !options.force {
        let names = scan
            .unsupported
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "recusado: instruções incompatíveis com a CPU: {names}"
        ));
    }
    if !scan.scanned && !options.force && info.isa_needed_level().is_some_and(|n| n > *level) {
        return Err(format!(
            "recusado: não foi possível escanear ({}) e a nota exige ISA acima da CPU; use --force por sua conta e risco",
            scan.reason
        ));
    }

    let Some(prop) = info.isa_needed.as_ref() else {
        if translations.is_empty() {
            println!("  Resultado                 : sem nota ISA needed; nada a patchear");
            return Ok(false);
        }
        return write_translated(path, options, &mut analysis);
    };
    let needed = prop.value.map(util::mask_to_level).unwrap_or(0);
    if needed <= *level && translations.is_empty() {
        println!("  Resultado                 : compatível; nada alterado");
        return Ok(false);
    }
    let value = util::level_to_mask(*level);
    if options.force && !scan.unsupported.is_empty() {
        eprintln!(
            "AVISO: --force ignora {} instruções incompatíveis; o binário pode falhar com SIGILL.",
            scan.unsupported.values().map(|v| v.count).sum::<usize>()
        );
    }
    if needed > *level {
        let slot = data
            .get_mut(prop.data_offset..prop.data_offset + 4)
            .ok_or("offset da nota ISA needed fora do arquivo")?;
        slot.copy_from_slice(&value.to_le_bytes());
    }
    write_translated(path, options, &mut analysis)
}

fn write_translated(
    path: &Path,
    options: &Options,
    analysis: &mut Analysis,
) -> Result<bool, String> {
    for plan in &analysis.translations {
        if let Some(bytes) = &plan.bytes {
            let end = plan
                .offset
                .checked_add(plan.orig_len)
                .ok_or("offset de patch inválido")?;
            let slot = analysis
                .data
                .get_mut(plan.offset..end)
                .ok_or("instrução traduzida fora do arquivo")?;
            if slot.len() != bytes.len() {
                return Err("tamanho da tradução difere do tamanho original".to_string());
            }
            slot.copy_from_slice(bytes);
        }
    }
    let trampoline_count = cave::apply(&mut analysis.data, &analysis.info, &analysis.translations)?;

    let output = if options.inplace {
        let mut backup = path.as_os_str().to_os_string();
        backup.push(".bak");
        let backup = PathBuf::from(backup);
        if backup.exists() {
            return Err(format!("backup já existe: {}", backup.display()));
        }
        backup
    } else {
        options
            .output
            .clone()
            .unwrap_or_else(|| default_output(path))
    };
    let mode = fs::metadata(path)
        .map_err(|e| format!("não foi possível ler permissões de {}: {e}", path.display()))?
        .permissions()
        .mode();
    let verified = elf::parse_elf(&analysis.data, &output.display().to_string())?;
    if verified
        .isa_needed_level()
        .is_some_and(|needed| needed > analysis.level)
    {
        return Err("verificação interna falhou: nota ISA acima do nível alvo".to_string());
    }

    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("não foi possível criar {}: {e}", parent.display()))?;
    let temp = create_temp(&analysis.data, mode, parent)?;
    let write_result = (|| {
        let candidate_scan = scan::scan_elf(&analysis.data, &verified, analysis.level);
        if !options.force && !candidate_scan.scanned {
            return Err(format!(
                "não foi possível verificar o arquivo traduzido: {}",
                candidate_scan.reason
            ));
        }
        if !options.force && !candidate_scan.unsupported.is_empty() {
            return Err(format!(
                "verificação pós-patch encontrou instruções incompatíveis: {}",
                candidate_scan
                    .unsupported
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        if options.inplace {
            let mut backup_name = path.as_os_str().to_os_string();
            backup_name.push(".bak");
            fs::copy(path, PathBuf::from(backup_name))
                .map_err(|e| format!("não foi possível criar backup: {e}"))?;
        }
        commit_temp(&temp, &output, options.force || options.inplace)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_result?;

    println!(
        "  Resultado                 : patch aplicado e reescaneado ({trampoline_count} trampolins)"
    );
    println!("  Saída                     : {}", output.display());
    if options.inplace {
        println!("  Backup                    : {}.bak", path.display());
    }
    Ok(false)
}

fn run() -> i32 {
    let options = match parse_args() {
        Ok(Some(options)) => options,
        Ok(None) => {
            usage();
            return 0;
        }
        Err(error) => {
            eprintln!("erro: {error}\n");
            usage();
            return 1;
        }
    };
    let mut status = 0;
    for path in &options.files {
        match patch_one(path, &options) {
            Ok(blocked) if blocked => status = status.max(2),
            Ok(_) => {}
            Err(error) => {
                eprintln!("Arquivo: {}\n✘ {error}", path.display());
                status = status.max(if error.starts_with("recusado:") { 2 } else { 1 });
            }
        }
    }
    status
}

fn main() {
    process::exit(run());
}
