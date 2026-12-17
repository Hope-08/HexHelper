use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use hexhelper_core::{
    load_bundle, localize_core_builds, rank_candidates, resolve_augment, resolve_hero,
    sync_and_save, AdviceCandidate, AdviceHero, AdvicePickedAugment, AdviceRequest, AppConfig,
    LlmAdvisor, LlmClient, SyncSource, Tag, DEFAULT_CACHE_PATH,
};

#[derive(Parser, Debug)]
#[command(name = "hex-cli", version, about = "HexHelper M1: 数据同步与极速/聪明层决策 CLI")]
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
    let cache_path = Path::new(DEFAULT_CACHE_PATH);
    let bundle = load_bundle(cache_path).map_err(|error| {
        format!(
            "读取缓存失败 ({}): {error}。请先运行 `cargo run -p hex-cli -- sync`",
            cache_path.display()
        )
    })?;

    let (resolved_hero, ranked) =
        rank_candidates(&bundle, hero, candidates).map_err(|error| error.to_string())?;

    println!(
        "=== 极速层 Wilson 95% 排序（英雄: {} / {}，基础胜率 {:.2}%）===",
        resolved_hero.name,
        resolved_hero.title,
        bundle
            .heroes
            .get(&resolved_hero.id)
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

    if no_llm {
        println!("\n已跳过聪明层（--no-llm）");
        return Ok(());
    }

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
        match resolve_augment(&bundle, query) {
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
        .map(|enemy| {
            resolve_hero(&bundle, enemy)
                .map(|resolved| resolved.name)
                .unwrap_or_else(|| enemy.clone())
        })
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
