//! Compact agent-facing subset of DeskDive 0.5.2. Discovery is offline.
//! Use the same schema to reject malformed calls before prompting or downloading.
use super::*;
use std::sync::LazyLock;

fn object(fields: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}

fn choice(fields: Value) -> Value {
    let mut schema = object(fields, &[]);
    schema["minProperties"] = json!(1);
    schema["maxProperties"] = json!(1);
    schema
}

pub(crate) static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let string = json!({"type":"string","minLength":1,"maxLength":256});
    let integer = json!({"type":"integer"});
    let size = json!({"type":"integer","minimum":1,"maximum":16384});
    let flag = json!({"type":"boolean"});
    let rect = object(
        json!({"x":integer,"y":integer,"width":size,"height":size}),
        &["x", "y", "width", "height"],
    );
    let observe = object(
        json!({
            "monitor_id":string,"include_image":flag,
            "max_size":{"type":"array","minItems":2,"maxItems":2,"items":size},
            "roi":rect
        }),
        &[],
    );
    let unit = json!({"type":"number","minimum":0,"maximum":1});
    let point = object(json!({"x":unit,"y":unit}), &["x", "y"]);
    let target = choice(json!({"point":point,"query":string}));
    let click = object(
        json!({"target":target,"button":{"type":"string","enum":["left","right","middle"]},"count":{"type":"integer","minimum":1,"maximum":3}}),
        &["target", "button", "count"],
    );
    let scroll = object(
        json!({"target":target,"delta":{"type":"integer","minimum":-20,"maximum":20}}),
        &["target", "delta"],
    );
    let movement = object(json!({"target":target}), &["target"]);
    let drag = object(json!({"from":target,"to":target}), &["from", "to"]);
    let chord = object(
        json!({"chord":{"type":"array","minItems":1,"maxItems":6,"items":{"type":"string","minLength":1,"maxLength":30}}}),
        &["chord"],
    );
    let action = choice(
        json!({"click":click,"move":movement,"drag":drag,"scroll":scroll,"key":chord,
        "text":{"type":"string","minLength":1,"maxLength":20000}}),
    );
    let step = choice(
        json!({"click":click,"move":movement,"scroll":scroll,"press_key":chord,
        "type_text":object(json!({"text":string}),&["text"]),
        "wait":object(json!({"ms":{"type":"integer","minimum":0,"maximum":1000}}),&["ms"])}),
    );
    let workflow = object(
        json!({"steps":{"type":"array","minItems":1,"maxItems":12,"items":step}}),
        &["steps"],
    );
    let envelope = object(
        json!({"session_id":string,"generation_id":integer,"seq":integer,"command_id":string,
        "scene_revision":integer,"observation_id":integer}),
        &[
            "session_id",
            "generation_id",
            "seq",
            "command_id",
            "scene_revision",
            "observation_id",
        ],
    );
    let act = object(
        json!({"envelope":envelope,"action":action,"workflow":workflow,"return_observation":flag}),
        &["envelope"],
    );
    let shape = choice(json!({
        "arrow":object(json!({"from":point,"to":point}),&["from","to"]),
        "label":object(json!({"at":point,"text":string}),&["at","text"]),
        "normalized_rect":object(json!({"top_left":point,"bottom_right":point}),&["top_left","bottom_right"])
    }));
    let annotate = object(
        json!({"envelope":envelope,"shapes":{"type":"array","maxItems":24,"items":shape}}),
        &["envelope", "shapes"],
    );
    let status = object(
        json!({"get_result":string,"wait_ms":{"type":"integer","minimum":0,"maximum":10000}}),
        &[],
    );
    let mut tools = Vec::new();
    let mut add = |name: &str, description: &str, input: Value, read: bool| {
        tools.push(json!({"name":name,"description":description,"inputSchema":input,"annotations":{"readOnlyHint":read,"destructiveHint":!read}}));
    };
    add(
        "desktop_observe",
        "Start here for desktop and browser control. DeskDive reads the visible screen. Default is a JPEG. include_image=false reads accessibility nodes. roi crops in desktop pixels. Only a full image can authorize input.",
        observe,
        true,
    );
    add(
        "desktop_act",
        "Copy the envelope of the latest full image. Supply one action or one workflow of up to 12 guarded steps (256 text characters total). Points are normalized 0..1 over the observed source. Read again after input unless a fresh image with envelope is returned. Never retry an uncertain effect blindly.",
        act,
        false,
    );
    add(
        "overlay_annotate",
        "Draw guidance on the latest full image using its envelope and normalized coordinates. Empty shapes clear the overlay.",
        annotate,
        false,
    );
    add(
        "session_status",
        "Check the current DeskDive session. For a reviewing action pass its decimal request_id as get_result, not the review_id or command_id. Never resubmit the action to check its result.",
        status,
        true,
    );
    add(
        "session_resume",
        "Check whether the user resumed locally. This cannot grant access or resume input.",
        object(json!({}), &[]),
        true,
    );
    add(
        "session_stop",
        "End Computer Use for the rest of this conversation turn.",
        object(json!({}), &[]),
        false,
    );
    tools
});

fn fits(s: &Value, v: &Value) -> bool {
    let limit = |key: &str, default: usize| s[key].as_u64().map_or(default, |n| n as usize);
    match s["type"].as_str() {
        Some("object") => v.as_object().is_some_and(|o| {
            (limit("minProperties", 0)..=limit("maxProperties", usize::MAX)).contains(&o.len())
                && s["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|k| o.contains_key(k.as_str().unwrap()))
                && o.iter().all(|(k, v)| fits(&s["properties"][k], v))
        }),
        Some("string") => v.as_str().is_some_and(|t| {
            !t.contains('\0')
                && (limit("minLength", 0)..=limit("maxLength", usize::MAX))
                    .contains(&t.chars().count())
                && s["enum"].as_array().is_none_or(|values| values.contains(v))
        }),
        Some("number" | "integer") => {
            (s["type"] == "number" || v.is_i64() || v.is_u64())
                && v.as_f64().is_some_and(|x| {
                    s["minimum"].as_f64().is_none_or(|min| x >= min)
                        && s["maximum"].as_f64().is_none_or(|max| x <= max)
                })
        }
        Some("boolean") => v.is_boolean(),
        Some("array") => v.as_array().is_some_and(|a| {
            (limit("minItems", 0)..=limit("maxItems", usize::MAX)).contains(&a.len())
                && a.iter().all(|v| fits(&s["items"], v))
        }),
        _ => false,
    }
}

fn check_action(action: &Value) -> Result<()> {
    if let Some(chord) = action["key"]["chord"]
        .as_array()
        .or_else(|| action["press_key"]["chord"].as_array())
    {
        let (key, modifiers) = chord.split_last().context("Empty chord")?;
        let key = key.as_str().unwrap().trim().to_ascii_lowercase();
        ensure!(
            !key.is_empty()
                && (key.len() == 1 && key.as_bytes()[0].is_ascii_graphic()
                    || matches!(
                        key.as_str(),
                        "return"
                            | "enter"
                            | "escape"
                            | "esc"
                            | "tab"
                            | "left"
                            | "right"
                            | "up"
                            | "down"
                            | "space"
                            | "home"
                            | "end"
                            | "pageup"
                            | "pagedown"
                            | "backspace"
                            | "delete"
                            | "f1"
                            | "f2"
                            | "f3"
                            | "f4"
                            | "f5"
                            | "f6"
                            | "f7"
                            | "f8"
                            | "f9"
                            | "f10"
                            | "f11"
                            | "f12"
                    )),
            "Invalid key"
        );
        for modifier in modifiers {
            let blocked = match modifier.as_str().unwrap().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => matches!(key.as_str(), "q" | "w" | "f4" | "esc" | "escape"),
                "alt" | "option" => matches!(
                    key.as_str(),
                    "f4" | "tab" | "escape" | "esc" | "delete" | "space"
                ),
                "cmd" | "command" | "meta" if cfg!(target_os = "macos") => matches!(
                    key.as_str(),
                    "q" | "w" | "l" | "tab" | "space" | "delete" | "backspace" | "escape" | "esc"
                ),
                "shift" => false,
                _ => true,
            };
            ensure!(!blocked, "Unsupported or protected shortcut");
        }
    }
    Ok(())
}

pub(super) fn validate(name: &str, args: &Value, review: Review) -> Result<()> {
    let schema = TOOLS
        .iter()
        .find(|t| t["name"] == name)
        .context("Unknown DeskDive tool")?;
    ensure!(
        fits(&schema["inputSchema"], args),
        "Invalid DeskDive arguments. Check the advertised tool schema."
    );
    if name == "desktop_act" {
        ensure!(
            args.get("action").is_some() ^ args.get("workflow").is_some(),
            "Specify exactly one action or workflow"
        );
        if let Some(steps) = args["workflow"]["steps"].as_array() {
            let mut chars = 0;
            for step in steps {
                if review == Review::Standard {
                    check_action(step)?;
                }
                if let Some(text) = step["type_text"]["text"].as_str() {
                    chars += text.chars().count();
                    ensure!(chars <= 256, "Workflow text exceeds 256 characters");
                }
            }
        } else if review == Review::Standard {
            check_action(&args["action"])?;
        }
    }
    Ok(())
}
