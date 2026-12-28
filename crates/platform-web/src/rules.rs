//! A deliberately local opt-in. The page can ask for a picker, never
//! supply the rules' name, bytes or a URL to be fetched.

use glasnost_app::game::RuleFiles;
use glasnost_app::{GameOptions, Status};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlDialogElement, HtmlInputElement};

pub(super) async fn launch(mut options: GameOptions) {
    match pick().await {
        Ok(files) => options.rule_files = files,
        Err(_) => {
            Status::Error(
                "Unable to open the local rules picker. Reload without rules=pick to skip it."
                    .into(),
            )
            .publish();
            return;
        }
    }
    if let Err(e) = glasnost_app::run_game(options) {
        Status::Error(e.to_string()).publish();
    }
}

async fn pick() -> Result<RuleFiles, JsValue> {
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or(JsValue::NULL)?;
    let body = doc.body().ok_or(JsValue::NULL)?;
    let dialog = doc
        .create_element("dialog")?
        .dyn_into::<HtmlDialogElement>()?;
    dialog.set_id("glasnost-rules");
    dialog.set_attribute("aria-labelledby", "rules-title")?;
    dialog.set_inner_html(include_str!("rules.html"));
    body.append_child(&dialog)?;
    let get = |id| doc.get_element_by_id(id).ok_or(JsValue::NULL);
    let input = get("rules-input")?.dyn_into::<HtmlInputElement>()?;
    let folder = get("rules-folder")?.dyn_into::<HtmlInputElement>()?;
    if doc.get_element_by_id("own-files").is_none() {
        get("rules-source")?.remove();
    }
    let error = get("rules-error")?;
    let selection = loop {
        dialog.set_return_value("");
        let closed = js_sys::Promise::new(&mut |resolve, _| dialog.set_onclose(Some(&resolve)));
        dialog.show_modal()?;
        JsFuture::from(closed).await?;
        dialog.set_onclose(None);
        if dialog.return_value() != "apply" {
            break RuleFiles::default();
        }
        match read(&input).await {
            Ok(files) => {
                let source = if folder.checked() { "folder" } else { "pack" };
                body.set_attribute("data-glasnost-rules", source)?;
                break files;
            }
            Err(why) => {
                error.set_text_content(Some(&why));
                input.set_value("");
            }
        }
    };
    dialog.remove();
    Ok(selection)
}

async fn read(input: &HtmlInputElement) -> Result<RuleFiles, String> {
    let mut files = RuleFiles::default();
    let file = input
        .files()
        .and_then(|list| list.get(0))
        .ok_or("Choose a rules file.")?;
    if file.size() > files.remaining() as f64 {
        return Err("Choose a rules file of at most 16 MiB.".into());
    }
    let buf = JsFuture::from(file.array_buffer())
        .await
        .map_err(|_| "Cannot read this file.")?;
    let text = String::from_utf8(js_sys::Uint8Array::new(&buf).to_vec())
        .map_err(|_| "Rules files must be UTF-8.")?;
    files.push(&file.name(), text)?;
    Ok(files)
}
