//! Built-in dedicated game server presets and live SteamCMD AppID metadata lookup.

use super::{GameArtwork, GameEnvField, GameMount, GamePort, GamePreset};
use serde::Serialize;

const STEAM_CDN: &str = "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps";

pub fn steam_artwork(game_appid: u32) -> GameArtwork {
    if game_appid == 0 {
        return GameArtwork {
            header_url: String::new(),
            hero_url: String::new(),
            logo_url: String::new(),
        };
    }
    GameArtwork {
        header_url: format!("{STEAM_CDN}/{game_appid}/header.jpg"),
        hero_url: format!("{STEAM_CDN}/{game_appid}/library_hero.jpg"),
        logo_url: format!("{STEAM_CDN}/{game_appid}/logo.png"),
    }
}

pub fn builtin_presets() -> Vec<GamePreset> {
    vec![
        GamePreset {
            id: "satisfactory".into(),
            name: "Satisfactory".into(),
            tagline: "Satisfactory is a first-person open-world factory building game with a dash of exploration and combat. Play alone or with friends, explore an alien planet, create multi-story factories, and enter conveyor belt heaven!".into(),
            game_appid: 526870,
            server_appid: 1690800,
            oci_image: "docker.io/wolveix/satisfactory-server:latest".into(),
            runtime_badge: "Linux Native".into(),
            recommended_cpus: 4,
            recommended_mem_mib: 8192,
            ports: vec![GamePort {
                port: 7777,
                protocol: "both".into(),
                label: "Game, Query & Server API".into(),
                is_query: false,
            }],
            mounts: vec![GameMount {
                host_subdir: "config".into(),
                container_path: "/config".into(),
            }],
            env_fields: vec![
                GameEnvField {
                    key: "MAXPLAYERS".into(),
                    label: "Max Players".into(),
                    default_value: "4".into(),
                    secret: false,
                    placeholder: "4".into(),
                    help: "Maximum concurrent pioneers (4-16)".into(),
                },
                GameEnvField {
                    key: "STEAMBETA".into(),
                    label: "Experimental Branch".into(),
                    default_value: "false".into(),
                    secret: false,
                    placeholder: "false".into(),
                    help: "Set to true to run the Experimental release".into(),
                },
                GameEnvField {
                    key: "AUTOSAVENUM".into(),
                    label: "Autosave Slots".into(),
                    default_value: "5".into(),
                    secret: false,
                    placeholder: "5".into(),
                    help: "Number of rotating autosaves to retain".into(),
                },
                GameEnvField {
                    key: "AUTOPAUSE".into(),
                    label: "Pause When Empty".into(),
                    default_value: "true".into(),
                    secret: false,
                    placeholder: "true".into(),
                    help: "Pauses factory simulation when no players are connected".into(),
                },
            ],
            artwork: steam_artwork(526870),
        },
        GamePreset {
            id: "space-engineers".into(),
            name: "Space Engineers".into(),
            tagline: "Space Engineers is an open-world sandbox game defined by creativity and exploration. Build space ships, wheeled vehicles, space stations and planetary outposts, and explore planets to gather resources.".into(),
            game_appid: 244850,
            server_appid: 298740,
            oci_image: "docker.io/devidian/spaceengineers:latest".into(),
            runtime_badge: "Wine / Proton".into(),
            recommended_cpus: 4,
            recommended_mem_mib: 8192,
            ports: vec![GamePort {
                port: 27016,
                protocol: "udp".into(),
                label: "Game & Steam Query".into(),
                is_query: true,
            }],
            mounts: vec![
                GameMount {
                    host_subdir: "instances".into(),
                    container_path: "/appdata/space-engineers/instances".into(),
                },
                GameMount {
                    host_subdir: "plugins".into(),
                    container_path: "/appdata/space-engineers/plugins".into(),
                },
                GameMount {
                    host_subdir: "dedicated".into(),
                    container_path: "/appdata/space-engineers/SpaceEngineersDedicated".into(),
                },
                GameMount {
                    host_subdir: "steamcmd".into(),
                    container_path: "/root/.steam".into(),
                },
            ],
            env_fields: vec![
                GameEnvField {
                    key: "INSTANCE_NAME".into(),
                    label: "Instance Name".into(),
                    default_value: "NexusSE".into(),
                    secret: false,
                    placeholder: "NexusSE".into(),
                    help: "Matches the folder name under instances/".into(),
                },
                GameEnvField {
                    key: "WINEDEBUG".into(),
                    label: "Wine Debug Level".into(),
                    default_value: "-all".into(),
                    secret: false,
                    placeholder: "-all".into(),
                    help: "Keep -all to avoid noisy Wine log spam".into(),
                },
            ],
            artwork: steam_artwork(244850),
        },
        GamePreset {
            id: "rust".into(),
            name: "Rust".into(),
            tagline: "The only aim in Rust is to survive. Everything wants you to die — the island's wildlife, other inhabitants, the environment, and other survivors. Do whatever it takes to last another night.".into(),
            game_appid: 252490,
            server_appid: 258550,
            oci_image: "docker.io/didstopia/rust-server:latest".into(),
            runtime_badge: "Linux Native".into(),
            recommended_cpus: 4,
            recommended_mem_mib: 12288,
            ports: vec![
                GamePort {
                    port: 28015,
                    protocol: "udp".into(),
                    label: "Game & Steam Query".into(),
                    is_query: true,
                },
                GamePort {
                    port: 28016,
                    protocol: "tcp".into(),
                    label: "Web RCON".into(),
                    is_query: false,
                },
                GamePort {
                    port: 28082,
                    protocol: "tcp".into(),
                    label: "Rust+ Companion".into(),
                    is_query: false,
                },
            ],
            mounts: vec![GameMount {
                host_subdir: "data".into(),
                container_path: "/steamcmd/rust".into(),
            }],
            env_fields: vec![
                GameEnvField {
                    key: "RUST_SERVER_NAME".into(),
                    label: "Server Name".into(),
                    default_value: "Nexus Rust Server".into(),
                    secret: false,
                    placeholder: "Nexus Rust Server".into(),
                    help: "Visible in the Rust server browser".into(),
                },
                GameEnvField {
                    key: "RUST_SERVER_MAXPLAYERS".into(),
                    label: "Max Players".into(),
                    default_value: "50".into(),
                    secret: false,
                    placeholder: "50".into(),
                    help: "Player slot cap".into(),
                },
                GameEnvField {
                    key: "RUST_SERVER_WORLDSIZE".into(),
                    label: "World Size".into(),
                    default_value: "3500".into(),
                    secret: false,
                    placeholder: "3500".into(),
                    help: "Map size in meters (1000-6000)".into(),
                },
                GameEnvField {
                    key: "RUST_SERVER_SEED".into(),
                    label: "Map Seed".into(),
                    default_value: "12345".into(),
                    secret: false,
                    placeholder: "12345".into(),
                    help: "Procedural map seed number".into(),
                },
                GameEnvField {
                    key: "RUST_RCON_PASSWORD".into(),
                    label: "RCON Password".into(),
                    default_value: "changeme-rcon".into(),
                    secret: true,
                    placeholder: "Strong RCON password".into(),
                    help: "Required for WebRCON admin tools".into(),
                },
                GameEnvField {
                    key: "RUST_OXIDE_ENABLED".into(),
                    label: "Enable Oxide / uMod (0 or 1)".into(),
                    default_value: "0".into(),
                    secret: false,
                    placeholder: "0".into(),
                    help: "Set to 1 to automatically install Oxide/uMod plugins".into(),
                },
            ],
            artwork: steam_artwork(252490),
        },
        GamePreset {
            id: "palworld".into(),
            name: "Palworld".into(),
            tagline: "Fight, farm, build and work alongside mysterious creatures called \"Pals\" in this multiplayer, open-world survival and crafting game!".into(),
            game_appid: 1623730,
            server_appid: 2394010,
            oci_image: "docker.io/thijsvanloef/palworld-server-docker:latest".into(),
            runtime_badge: "Linux Native".into(),
            recommended_cpus: 4,
            recommended_mem_mib: 16384,
            ports: vec![
                GamePort {
                    port: 8211,
                    protocol: "udp".into(),
                    label: "Game Port".into(),
                    is_query: false,
                },
                GamePort {
                    port: 27015,
                    protocol: "udp".into(),
                    label: "Steam Query".into(),
                    is_query: true,
                },
                GamePort {
                    port: 25575,
                    protocol: "tcp".into(),
                    label: "RCON".into(),
                    is_query: false,
                },
            ],
            mounts: vec![GameMount {
                host_subdir: "data".into(),
                container_path: "/palworld".into(),
            }],
            env_fields: vec![
                GameEnvField {
                    key: "SERVER_NAME".into(),
                    label: "Server Name".into(),
                    default_value: "Nexus Palworld".into(),
                    secret: false,
                    placeholder: "Nexus Palworld".into(),
                    help: "Shown in Palworld community/server list".into(),
                },
                GameEnvField {
                    key: "PLAYERS".into(),
                    label: "Max Players".into(),
                    default_value: "16".into(),
                    secret: false,
                    placeholder: "16".into(),
                    help: "Recommended 4-32 depending on host RAM".into(),
                },
                GameEnvField {
                    key: "PORT".into(),
                    label: "Game UDP Port".into(),
                    default_value: "8211".into(),
                    secret: false,
                    placeholder: "8211".into(),
                    help: "Default Palworld UDP port".into(),
                },
                GameEnvField {
                    key: "SERVER_PASSWORD".into(),
                    label: "Join Password (optional)".into(),
                    default_value: String::new(),
                    secret: true,
                    placeholder: "Leave blank for open server".into(),
                    help: "Password required for players to join".into(),
                },
                GameEnvField {
                    key: "ADMIN_PASSWORD".into(),
                    label: "Admin / RCON Password".into(),
                    default_value: "changeme-admin".into(),
                    secret: true,
                    placeholder: "Strong admin password".into(),
                    help: "Used for /AdminLogin and RCON commands".into(),
                },
                GameEnvField {
                    key: "COMMUNITY".into(),
                    label: "List in Community Servers".into(),
                    default_value: "false".into(),
                    secret: false,
                    placeholder: "false".into(),
                    help: "Set to true to advertise publicly".into(),
                },
                GameEnvField {
                    key: "UPDATE_ON_BOOT".into(),
                    label: "Auto-Update on Boot".into(),
                    default_value: "true".into(),
                    secret: false,
                    placeholder: "true".into(),
                    help: "Runs SteamCMD update automatically on start".into(),
                },
            ],
            artwork: steam_artwork(1623730),
        },
        GamePreset {
            id: "valheim".into(),
            name: "Valheim".into(),
            tagline: "A brutal exploration and survival game for 1–10 players, set in a procedurally-generated purgatory inspired by Viking culture. Battle, build, and conquer your way to a saga worthy of Odin's patronage!".into(),
            game_appid: 892970,
            server_appid: 896660,
            oci_image: "docker.io/lloesche/valheim-server:latest".into(),
            runtime_badge: "Linux Native".into(),
            recommended_cpus: 2,
            recommended_mem_mib: 4096,
            ports: vec![
                GamePort {
                    port: 2456,
                    protocol: "udp".into(),
                    label: "Game Port".into(),
                    is_query: false,
                },
                GamePort {
                    port: 2457,
                    protocol: "udp".into(),
                    label: "Steam Query".into(),
                    is_query: true,
                },
                GamePort {
                    port: 2458,
                    protocol: "udp".into(),
                    label: "PlayFab / Crossplay".into(),
                    is_query: false,
                },
            ],
            mounts: vec![
                GameMount {
                    host_subdir: "config".into(),
                    container_path: "/config".into(),
                },
                GameMount {
                    host_subdir: "data".into(),
                    container_path: "/opt/valheim".into(),
                },
            ],
            env_fields: vec![
                GameEnvField {
                    key: "SERVER_NAME".into(),
                    label: "Server Name".into(),
                    default_value: "Nexus Valheim".into(),
                    secret: false,
                    placeholder: "Nexus Valheim".into(),
                    help: "Displayed in the Valheim Join Game menu".into(),
                },
                GameEnvField {
                    key: "WORLD_NAME".into(),
                    label: "World Name".into(),
                    default_value: "Midgard".into(),
                    secret: false,
                    placeholder: "Midgard".into(),
                    help: "Name of the world save file".into(),
                },
                GameEnvField {
                    key: "SERVER_PASS".into(),
                    label: "Server Password (5+ chars)".into(),
                    default_value: "valheim123".into(),
                    secret: true,
                    placeholder: "Minimum 5 characters".into(),
                    help: "Valheim requires a password of at least 5 characters".into(),
                },
                GameEnvField {
                    key: "SERVER_PUBLIC".into(),
                    label: "Public Server".into(),
                    default_value: "false".into(),
                    secret: false,
                    placeholder: "false".into(),
                    help: "Set to true to appear in the public community list".into(),
                },
                GameEnvField {
                    key: "SERVER_ARGS".into(),
                    label: "Extra Launch Args".into(),
                    default_value: "-crossplay".into(),
                    secret: false,
                    placeholder: "-crossplay".into(),
                    help: "Optional flags such as -crossplay or world modifiers".into(),
                },
            ],
            artwork: steam_artwork(892970),
        },
    ]
}

pub fn find_preset(id: &str) -> Option<GamePreset> {
    builtin_presets().into_iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, Serialize)]
pub struct SteamAppLookup {
    pub appid: u32,
    pub parent_appid: u32,
    pub name: String,
    pub app_type: String,
    pub description: String,
    pub os_list: Vec<String>,
    pub windows_only: bool,
    pub branches: Vec<String>,
    pub suggested_launch: String,
    pub artwork: GameArtwork,
}

/// Queries `api.steamcmd.net/v1/info/<appid>` + Steam Store `appdetails` to resolve a custom
/// SteamCMD dedicated server's human name, parent store AppID, OS support, available branches,
/// launch executable, artwork, and Steam Store short description.
pub async fn lookup_steam_app(appid: u32) -> Result<SteamAppLookup, String> {
    if appid == 0 {
        return Err("invalid Steam AppID".into());
    }
    let url = format!("https://api.steamcmd.net/v1/info/{appid}");
    let out = tokio::process::Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "6", "--max-time", "12", &url])
        .output()
        .await
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Steam metadata lookup failed (exit {})",
            out.status
        ));
    }
    let mut info = parse_steamcmd_info_json(appid, &out.stdout)?;
    if let Some(desc) = fetch_steam_short_description(info.parent_appid).await {
        info.description = desc;
    }
    Ok(info)
}

async fn fetch_steam_short_description(store_appid: u32) -> Option<String> {
    if store_appid == 0 {
        return None;
    }
    let url = format!(
        "https://store.steampowered.com/api/appdetails?appids={store_appid}&filters=short_description&l=english"
    );
    let out = tokio::process::Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "4", "--max-time", "6", &url])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let desc = val
        .get(store_appid.to_string())?
        .get("data")?
        .get("short_description")?
        .as_str()?
        .trim();
    (!desc.is_empty()).then(|| desc.to_string())
}

pub fn parse_steamcmd_info_json(appid: u32, bytes: &[u8]) -> Result<SteamAppLookup, String> {
    let val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Steam metadata JSON: {e}"))?;
    let key = appid.to_string();
    let app = val
        .get("data")
        .and_then(|d| d.get(&key))
        .ok_or_else(|| format!("Steam AppID {appid} not found"))?;
    let common = app.get("common").unwrap_or(&serde_json::Value::Null);
    let name = common
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Steam Dedicated Server")
        .to_string();
    let app_type = common
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("Tool")
        .to_string();
    let parent_appid = common
        .get("parent")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .map(|n| n as u32)
        .filter(|&n| n > 0)
        .unwrap_or(appid);

    let os_list: Vec<String> = common
        .get("oslist")
        .and_then(|v| v.as_str())
        .map(|s| {
            s.split(',')
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let windows_only =
        os_list.iter().any(|o| o == "windows") && !os_list.iter().any(|o| o == "linux");

    let mut branches: Vec<String> = app
        .get("depots")
        .and_then(|d| d.get("branches"))
        .and_then(|b| b.as_object())
        .map(|obj| obj.keys().cloned().collect())
        .unwrap_or_default();
    branches.sort_by(|a, b| match (a.as_str(), b.as_str()) {
        ("public", _) => std::cmp::Ordering::Less,
        (_, "public") => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });

    let suggested_launch = extract_suggested_launch(app);

    Ok(SteamAppLookup {
        appid,
        parent_appid,
        name,
        app_type,
        description: String::new(),
        os_list,
        windows_only,
        branches,
        suggested_launch,
        artwork: steam_artwork(parent_appid),
    })
}

fn extract_suggested_launch(app: &serde_json::Value) -> String {
    let Some(launches) = app
        .get("config")
        .and_then(|c| c.get("launch"))
        .and_then(|l| l.as_object())
    else {
        return String::new();
    };
    let mut fallback = String::new();
    for entry in launches.values() {
        let Some(exe) = entry.get("executable").and_then(|v| v.as_str()) else {
            continue;
        };
        let exe_clean = exe.trim().replace('\\', "/");
        if exe_clean.is_empty() {
            continue;
        }
        let args = entry
            .get("arguments")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let cmd = if args.is_empty() {
            format!("./{exe_clean}")
        } else {
            format!("./{exe_clean} {args}")
        };
        let os = entry
            .get("config")
            .and_then(|c| c.get("oslist"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if os.contains("linux") {
            return cmd;
        }
        if fallback.is_empty() {
            fallback = cmd;
        }
    }
    fallback
}
