use std::env;
use std::process;

use pppixel_cli::run_cli_args;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!(
            "PPPixel AI-Agent CLI v3.0\n\
             Usage: pppixel [--project <dir>] [--json] [--no-daemon] <domain> <verb> [options]\n\n\
             Domains:\n\
               project init [--dir <path>] [--name <name>] [--template arpg|tactics|platformer|night_raid] [--style cozy-pastel|neon-noir|dungeon-ember]\n\
               style init [--preset <name>] [--expected-revision N]\n\
               style validate [--file <rel-path>]\n\
               scene create <name> [--template <tpl>] [--expected-revision N]\n\
               scene place <entity> [--scene <name>] [--x F --y F --z F --yaw F --scale F --prefab S --vox-asset S] [--expected-revision N]\n\
               scene transform <id> [--scene <name>] [--x F --y F --z F --yaw F --pitch F --roll F --scale F] [--expected-revision N]\n\
               scene lighting [--scene <name>] [--night F --time-of-day F --global-wetness F --sun-azimuth F --sun-elevation F] [--expected-revision N]\n\
               scene wind [--scene <name>] [--enabled B --strength F --dir-x F --dir-z F --wave-speed F] [--expected-revision N]\n\
               scene validate [--scene <name>]\n\
               vox build (--spec <json> | --preset cottage) [--out <rel.vox>] [--collider-layer solid|ground|decor|trigger] [--expected-revision N]\n\
               vox project --graybox <rel.vox> (--front/--right/--back/--left/--top/--diag45 <png> | --sheet <png> --grid C,R --order <axes>) [--emissive-mask axis:png] [--relief-mask axis:png] [--iou-threshold F] [--mismatch-out <png>] [--out <rel.vox>]\n\
               vox from-views [--name <name>] (--front/--right/--back/--left/--top/--diag45 <png> | --sheet <png> --grid C,R --order <axes>) [--height-vox N | --size X,Y,Z] [--vote-ratio F] [--min-thickness N] [--iou-threshold F] [--mismatch-out <png>] [--out <rel.vox>]\n\
               vox assemble (--spec <json> | --parts <a.vox,b.vox>) [--out <rel.vox>] [--expected-revision N]\n\
               vox inspect <rel.vox> [--strict]\n\
               render capture [--scene <name> | --vox <rel.vox>] [--mode beauty|turntable|guide|debug] [--debug-view lit|normals|depth|albedo|wetness] [--frames N --seed U64] [--width W --height H] [--out <png>]\n\
               sim verify [--scene <name>] [--script <luau>] [--frames N] [--seed U64] [--repeat N]\n\
               build pack [--out <bundle.pppak>]\n\
               build native [--out <dir>]\n\
               play [--scene <name>]\n\
               daemon status | stop"
        );
        process::exit(0);
    }

    let (exit_code, envelope, json_mode) = run_cli_args(&args);
    if json_mode {
        println!("{}", serde_json::to_string(&envelope).unwrap_or_default());
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&envelope).unwrap_or_default()
        );
    }
    process::exit(exit_code);
}
