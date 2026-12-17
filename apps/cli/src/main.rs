use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Parser, Subcommand};
use hexhelper_capture::{
    load_image, match_slots_to_bundle, recognize_layout, render_augment_screenshot, save_png,
    LayoutConfig, OnnxOcrEngine, DEFAULT_LAYOUT_DIR, DEFAULT_OCR_DIR, OCR_DICT_FILE,
    OCR_DICT_URLS, OCR_MIN_DICT_LINES, OCR_MIN_MODEL_BYTES, OCR_MODEL_FILE, OCR_MODEL_URLS,
    SAMPLE_AUGMENT_NAMES,
};
use hexhelper_core::{
    load_bundle, localize_core_builds, rank_candidates, resolve_augment, resolve_hero,
    sync_and_save, AdviceCandidate, AdviceHero, AdvicePickedAugment, AdviceRequest, AppConfig,
    CandidateScore, KnowledgeBundle, LlmAdvisor, LlmClient, ResolvedHero, SyncSource, Tag,
    DEFAULT_CACHE_PATH,
};
use hexhelper_lol_api::{FixtureGameStateSource, GameStateSource};

#[derive(Parser, Debug)]
#[command(name = "hex-cli", version, about = "HexHelper M2: 数据同步、离线回放与 OCR 感知 CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// 拉取 aramhex-data 胜率数据与 CommunityDragon 中文海克斯原文，写入本地缓存
    Sync,
    /// 对候选海克斯执行 Wilson 95% 极速层排序，并可调用多协议 LLM 聪明层
    Advise {
        /// 当前英雄名称（支持模糊匹配与常见昵称）
        #[arg(long)]
        hero: String,
        /// 候选海克斯名称，逗号分隔
        #[arg(long)]
        candidates: String,
        /// 已选海克斯名称，逗号分隔
        #[arg(long, default_value = "")]
        picked: String,
        /// 敌方英雄名称，逗号分隔
        #[arg(long, default_value = "")]
        enemies: String,
        /// 配置文件路径（默认 config.json，其次回退 config.example.json 仅用于读取结构）
        #[arg(long)]
        config: Option<PathBuf>,
        /// 仅运行极速层，不调用 LLM
        #[arg(long)]
        no_llm: bool,
    },
    /// 幂等下载轻量中文 ONNX OCR 模型到 data/models/ocr/
    DownloadOcr {
        /// 模型输出目录（默认 data/models/ocr）
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// 离线回放：对多分辨率截图执行裁剪 + ONNX OCR + 模糊匹配 + Wilson 排序
    Replay {
        /// 海克斯三选一截图路径
        #[arg(long)]
        image: PathBuf,
        /// allgamedata 格式的对局样本 JSON
        #[arg(long)]
        match_json: PathBuf,
        /// 配置文件路径（默认 config.json，其次回退 config.example.json）
        #[arg(long)]
        config: Option<PathBuf>,
        /// 仅运行 OCR + 极速层，不调用 LLM
        #[arg(long)]
        no_llm: bool,
    },
    /// 用 Windows 系统自带中文字体生成多分辨率海克斯三选一模拟截图
    GenFixtures {
        /// 输出目录（默认 fixtures）
        #[arg(long, default_value = "fixtures")]
        out_dir: PathBuf,
    },
}

#[tokio::main]
async fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();
    let cli = Cli::parse();
    if let Err(error) = run(cli).await {
        eprintln!("错误: {error}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Sync => run_sync().await,
        Commands::Advise {
            hero,
            candidates,
            picked,
            enemies,
            config,
            no_llm,
        } => {
            run_advise(
                &hero,
                &split_list(&candidates),
                &split_list(&picked),
                &split_list(&enemies),
                config.as_deref(),
                no_llm,
            )
            .await
        }
        Commands::DownloadOcr { dir } => run_download_ocr(dir.as_deref()).await,
        Commands::Replay {
            image,
            match_json,
            config,
            no_llm,
        } => run_replay(&image, &match_json, config.as_deref(), no_llm).await,
        Commands::GenFixtures { out_dir } => run_gen_fixtures(&out_dir),
    }
}

async fn run_sync() -> Result<(), String> {
    let cache_path = Path::new(DEFAULT_CACHE_PATH);
    let source = SyncSource::default();
    let bundle = sync_and_save(&source, cache_path).await.map_err(|error| {
        format!(
            "数据同步失败（已有缓存不会被覆盖）: {error}"
        )
    })?;
    println!("同步成功: {}", cache_path.display());
    println!("  补丁: {} (seq {})", bundle.meta.patch, bundle.meta.seq);
    if let Some(snapshot) = &bundle.meta.snapshot_at {
        println!("  数据截至: {snapshot}");
    }
    println!(
        "  英雄: {} | 海克斯: {} | 含中文原文描述: {}",
        bundle.meta.hero_count, bundle.meta.augment_count, bundle.meta.described_augment_count
    );
    Ok(())
}

async fn run_advise(
    hero: &str,
    candidates: &[String],
    picked: &[String],
    enemies: &[String],
    config_path: Option<&Path>,
    no_llm: bool,
) -> Result<(), String> {
    if candidates.is_empty() {
        return Err("--candidates 不能为空".to_string());
    }
    let bundle = load_cached_bundle()?;
    let (resolved_hero, ranked) =
        rank_candidates(&bundle, hero, candidates).map_err(|error| error.to_string())?;

    print_ranking(&bundle, &resolved_hero, &ranked);

    if no_llm {
        println!("\n已跳过聪明层（--no-llm）");
        return Ok(());
    }
    call_llm_advisor(&bundle, &resolved_hero, &ranked, picked, enemies, config_path).await
}

async fn run_download_ocr(dir: Option<&Path>) -> Result<(), String> {
    let dir = dir.unwrap_or_else(|| Path::new(DEFAULT_OCR_DIR));
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("创建 OCR 目录 {} 失败: {error}", dir.display()))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(10))
        .no_proxy()
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|error| format!("构建下载客户端失败: {error}"))?;

    ensure_asset(
        &client,
        &dir.join(OCR_MODEL_FILE),
        OCR_MODEL_URLS,
        "PP-OCRv4 中文识别模型",
        |bytes| {
            if (bytes.len() as u64) < OCR_MIN_MODEL_BYTES {
                return Err(format!(
                    "文件过小 ({} < {OCR_MIN_MODEL_BYTES} bytes)",
                    bytes.len()
                ));
            }
            if bytes.windows(5).any(|window| window.eq_ignore_ascii_case(b"<html")) {
                return Err("返回内容疑似 HTML 错误页".to_string());
            }
            Ok(())
        },
    )
    .await?;
    ensure_asset(
        &client,
        &dir.join(OCR_DICT_FILE),
        OCR_DICT_URLS,
        "PP-OCRv4 中文字符字典",
        |bytes| {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| format!("字典不是合法 UTF-8: {error}"))?;
            let lines = text.lines().count();
            if lines < OCR_MIN_DICT_LINES {
                return Err(format!("字典行数过少 ({lines} < {OCR_MIN_DICT_LINES})"));
            }
            Ok(())
        },
    )
    .await?;
    println!("OCR 模型就绪目录: {}", dir.display());
    Ok(())
}

async fn ensure_asset(
    client: &reqwest::Client,
    path: &Path,
    urls: &[&str],
    label: &str,
    validate: impl Fn(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    if path.exists() {
        let existing = std::fs::read(path)
            .map_err(|error| format!("读取已有文件 {} 失败: {error}", path.display()))?;
        if validate(&existing).is_ok() {
            println!("{label} 已存在且校验通过，跳过下载: {}", path.display());
            return Ok(());
        }
        println!("{label} 已存在但校验失败，重新下载: {}", path.display());
    }

    let mut errors = Vec::new();
    for round in 0..3 {
        for url in urls {
            let response = match client.get(*url).send().await {
                Ok(response) => response,
                Err(error) => {
                    let mut detail = format!("{error}");
                    let mut source = std::error::Error::source(&error);
                    while let Some(cause) = source {
                        detail.push_str(&format!(": {cause}"));
                        source = cause.source();
                    }
                    errors.push(format!("{url} -> 请求失败: {detail}"));
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                errors.push(format!("{url} -> HTTP {status}"));
                continue;
            }
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(format!("{url} -> 读取响应失败: {error}"));
                    continue;
                }
            };
            if let Err(error) = validate(&bytes) {
                errors.push(format!("{url} -> 校验失败: {error}"));
                continue;
            }
            write_atomic(path, &bytes)?;
            println!("已下载 {label}: {} ({} bytes)", path.display(), bytes.len());
            return Ok(());
        }
        if round < 2 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    Err(format!(
        "下载 {label} 失败，已尝试全部镜像:\n  {}",
        errors.join("\n  ")
    ))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)
        .map_err(|error| format!("写入临时文件 {} 失败: {error}", tmp.display()))?;
    if path.exists() {
        std::fs::remove_file(path)
            .map_err(|error| format!("替换旧文件 {} 失败: {error}", path.display()))?;
    }
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("重命名 {} 失败: {error}", path.display())
    })
}

async fn run_replay(
    image_path: &Path,
    match_json_path: &Path,
    config_path: Option<&Path>,
    no_llm: bool,
) -> Result<(), String> {
    let bundle = load_cached_bundle()?;
    let fixture = FixtureGameStateSource::new(match_json_path);
    let context = fixture.fetch_state().await.map_err(|error| {
        format!(
            "读取对局样本 {} 失败: {error}",
            match_json_path.display()
        )
    })?;

    let frame = load_image(image_path).map_err(|error| error.to_string())?;
    print!("=== 离线回放 ===");
    println!();
    println!(
        "截图: {} ({}x{})",
        image_path.display(),
        frame.width(),
        frame.height()
    );
    println!(
        "对局样本: {} (hero={}, enemies={})",
        match_json_path.display(),
        context.hero.as_deref().unwrap_or("未知"),
        if context.enemies.is_empty() {
            "未知".to_string()
        } else {
            context.enemies.join("、")
        }
    );

    let layout_dir = Path::new(DEFAULT_LAYOUT_DIR);
    let layout_file = hexhelper_capture::layout_path(layout_dir, frame.width(), frame.height());
    let layout = LayoutConfig::load_for_resolution(layout_dir, frame.width(), frame.height())
        .map_err(|error| error.to_string())?;
    if layout_file.exists() {
        println!("布局: {}", layout_file.display());
    } else {
        println!(
            "布局: 默认中心锚点比例（未找到 {}）",
            layout_file.display()
        );
    }

    let engine = OnnxOcrEngine::from_default_paths().map_err(|error| error.to_string())?;
    let recognized = recognize_layout(&engine, &frame, &layout).map_err(|error| error.to_string())?;
    let matched = match_slots_to_bundle(&bundle, &recognized);
    for slot in &matched {
        let matched_text = match &slot.resolved {
            Some(resolved) => format!(
                "{}（id={}, 匹配度 {:.2}）",
                resolved.name, resolved.id, resolved.match_score
            ),
            None => "未匹配".to_string(),
        };
        println!(
            "槽位 {}: OCR='{}'（置信度 {:.2}）-> {}",
            slot.slot + 1,
            slot.raw_text,
            slot.ocr_confidence,
            matched_text
        );
    }

    let candidate_names: Vec<String> = matched
        .iter()
        .filter_map(|slot| slot.resolved.as_ref().map(|resolved| resolved.name.clone()))
        .collect();
    if candidate_names.is_empty() {
        return Err("OCR 未匹配到任何海克斯，无法执行 Wilson 排序".to_string());
    }

    let hero_raw = context
        .hero
        .as_deref()
        .ok_or_else(|| "对局样本缺少当前英雄（activePlayer/allPlayers）".to_string())?;
    let hero_name = resolve_hero_or_id(&bundle, hero_raw)
        .ok_or_else(|| format!("无法在对局知识库中解析当前英雄 '{hero_raw}'"))?;
    let (resolved_hero, ranked) =
        rank_candidates(&bundle, &hero_name, &candidate_names).map_err(|error| error.to_string())?;
    print_ranking(&bundle, &resolved_hero, &ranked);

    if no_llm {
        println!("\n已跳过聪明层（--no-llm）");
        return Ok(());
    }
    call_llm_advisor(
        &bundle,
        &resolved_hero,
        &ranked,
        &context.picked_augments,
        &context.enemies,
        config_path,
    )
    .await
}

fn run_gen_fixtures(out_dir: &Path) -> Result<(), String> {
    let layout = LayoutConfig::default();
    for (file_name, width, height) in [
        ("sample_1080p.png", 1920, 1080),
        ("sample_3440x1440.png", 3440, 1440),
    ] {
        let image = render_augment_screenshot(width, height, &SAMPLE_AUGMENT_NAMES, &layout)
            .map_err(|error| error.to_string())?;
        let path = out_dir.join(file_name);
        save_png(&path, &image).map_err(|error| error.to_string())?;
        println!("已生成模拟截图: {} ({}x{})", path.display(), width, height);
    }
    Ok(())
}

fn load_cached_bundle() -> Result<KnowledgeBundle, String> {
    let cache_path = Path::new(DEFAULT_CACHE_PATH);
    load_bundle(cache_path).map_err(|error| {
        format!(
            "读取缓存失败 ({}): {error}。请先运行 `cargo run -p hex-cli -- sync`",
            cache_path.display()
        )
    })
}

fn resolve_hero_or_id(bundle: &KnowledgeBundle, query: &str) -> Option<String> {
    if let Some(resolved) = resolve_hero(bundle, query) {
        return Some(resolved.name);
    }
    bundle.heroes.get(query).map(|hero| hero.name.clone())
}

fn resolve_hero_display(bundle: &KnowledgeBundle, query: &str) -> String {
    resolve_hero_or_id(bundle, query).unwrap_or_else(|| query.to_string())
}

fn print_ranking(bundle: &KnowledgeBundle, hero: &ResolvedHero, ranked: &[CandidateScore]) {
    println!(
        "=== 极速层 Wilson 95% 排序（英雄: {} / {}，基础胜率 {:.2}%）===",
        hero.name,
        hero.title,
        bundle
            .heroes
            .get(&hero.id)
            .map(|item| item.win_rate * 100.0)
            .unwrap_or(0.0)
    );
    for (index, candidate) in ranked.iter().enumerate() {
        let tags = if candidate.tags.is_empty() {
            "无".to_string()
        } else {
            candidate
                .tags
                .iter()
                .map(Tag::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        };
        println!(
            "{}. {} [{}]（输入: {}，匹配度 {:.2}）",
            index + 1,
            candidate.augment_name,
            candidate.rarity,
            candidate.query,
            candidate.match_score
        );
        println!(
            "   全分段: Wilson {:.2}% | 胜率 {:.2}% | {} 场",
            candidate.all_wilson * 100.0,
            candidate.all_win_rate * 100.0,
            candidate.all_games
        );
        println!(
            "   高分段: Wilson {:.2}% | 胜率 {:.2}% | {} 场",
            candidate.top_wilson * 100.0,
            candidate.top_win_rate * 100.0,
            candidate.top_games
        );
        println!("   标签: {tags}");
    }
}

async fn call_llm_advisor(
    bundle: &KnowledgeBundle,
    resolved_hero: &ResolvedHero,
    ranked: &[CandidateScore],
    picked: &[String],
    enemies: &[String],
    config_path: Option<&Path>,
) -> Result<(), String> {
    let config_file = match config_path {
        Some(path) => path.to_path_buf(),
        None => {
            let primary = PathBuf::from("config.json");
            if primary.exists() {
                primary
            } else {
                PathBuf::from("config.example.json")
            }
        }
    };
    if !config_file.exists() {
        println!(
            "\n未找到配置文件 {}，跳过聪明层。可复制 config.example.json 为 config.json 并填入 API Key。",
            config_file.display()
        );
        return Ok(());
    }
    let config = AppConfig::load(&config_file)
        .map_err(|error| format!("加载配置 {} 失败: {error}", config_file.display()))?;
    if !config.llm.enabled {
        println!("\n配置中 llm.enabled=false，跳过聪明层");
        return Ok(());
    }

    let mut picked_augments = Vec::new();
    for query in picked {
        match resolve_augment(bundle, query) {
            Some(resolved) => {
                let description = bundle
                    .augments
                    .get(&resolved.id)
                    .map(|item| item.description.clone())
                    .unwrap_or_default();
                picked_augments.push(AdvicePickedAugment {
                    name: resolved.name,
                    description,
                });
            }
            None => {
                eprintln!("提示: 已选海克斯 '{}' 未匹配到本地数据，按原文名称传入", query);
                picked_augments.push(AdvicePickedAugment {
                    name: query.clone(),
                    description: String::new(),
                });
            }
        }
    }

    let advice_candidates: Vec<AdviceCandidate> = ranked
        .iter()
        .map(|candidate| AdviceCandidate {
            name: candidate.augment_name.clone(),
            rarity: candidate.rarity.clone(),
            description: candidate.description.clone(),
            all_win_rate: candidate.all_win_rate,
            all_games: candidate.all_games,
            all_wilson: candidate.all_wilson,
            top_win_rate: candidate.top_win_rate,
            top_games: candidate.top_games,
            top_wilson: candidate.top_wilson,
            tags: candidate.tags.clone(),
        })
        .collect();

    let enemy_names: Vec<String> = enemies
        .iter()
        .map(|enemy| resolve_hero_display(bundle, enemy))
        .collect();

    let raw_core_builds = bundle
        .heroes
        .get(&resolved_hero.id)
        .map(|item| {
            item.core_builds
                .iter()
                .take(3)
                .map(|build| build.items.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let core_builds = localize_core_builds(&raw_core_builds, &bundle.items);
    let hero_win_rate = bundle
        .heroes
        .get(&resolved_hero.id)
        .map(|item| item.win_rate)
        .unwrap_or(0.0);

    let request = AdviceRequest {
        hero: AdviceHero {
            name: resolved_hero.name.clone(),
            title: resolved_hero.title.clone(),
            win_rate: hero_win_rate,
            core_builds,
        },
        picked: picked_augments,
        candidates: advice_candidates,
        enemies: enemy_names,
    };

    let client = LlmClient::from_config(&config).map_err(|error| error.to_string())?;
    println!(
        "\n正在调用聪明层 (profile={}, protocol={}) ...",
        client.profile_name(),
        client.protocol().as_str()
    );
    let response = client
        .advise(&request)
        .await
        .map_err(|error| format!("聪明层调用失败: {error}"))?;
    println!("=== 聪明层建议 ===");
    let pretty = serde_json::to_string_pretty(&response)
        .map_err(|error| format!("序列化建议失败: {error}"))?;
    println!("{pretty}");
    Ok(())
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split([',', '，'])
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| item.to_string())
        .collect()
}
