use std::collections::{HashMap, HashSet};

use reqwest::Url;

use super::families::{has_member, member, method_names};
use super::{Extractor, RuleResult, arg, slot_type};

pub(super) fn resource_domains(e: &mut Extractor<'_, '_>) -> RuleResult {
    let mut registries = Vec::new();
    for class in &e.index.classes {
        let methods = method_names(e, class, true)?;
        let mut results = HashSet::new();
        let mut clips = Vec::new();
        for (id, name, method) in &methods {
            if !e.index.bodies.contains_key(id) {
                continue;
            }
            let code = e.code(*id)?;
            if !has_member(e, &code, &["callproperty"], "hasDefinition")?
                || !has_member(e, &code, &["callproperty"], "getDefinition")?
                || !has_member(e, &code, &["coerce"], "flash.system::ApplicationDomain")?
            {
                continue;
            }
            let returns = e.name(method.returns)?;
            if returns == "flash.display::MovieClip" && e.params(method)? == ["String", "Boolean"] {
                clips.push((*id, name.clone()));
            }
            results.insert(returns);
        }
        if ["flash.display::BitmapData", "flash.display::MovieClip", "Class"].into_iter().all(|name| results.contains(name))
            && let Some((id, _)) = clips.first()
        {
            e.emit("domain_manager_class_name", e.name(class.name)?, class, *id, "static resource registry provides BitmapData, MovieClip and Class through typed ApplicationDomains", &[])?;
            registries.push((class, clips, methods));
        }
    }
    if let [(class, clips, methods)] = registries.as_slice() {
        for (id, name) in clips {
            e.emit("get_definition", name.clone(), class, *id, "String/Boolean MovieClip factory using native hasDefinition and getDefinition", &[])?;
        }
        for (id, name, method) in methods {
            if e.params(method)? == ["String", "String"] && e.name(method.returns)? == "flash.display::Bitmap"
                && e.index.bodies.contains_key(id) && has_member(e, &e.code(*id)?, &["constructprop"], "flash.display::Bitmap")?
            {
                e.emit("load_img", name.clone(), class, *id, "String/String Bitmap constructor wrapper on identified resource registry", &[])?;
            }
        }
    }
    for class in &e.index.classes {
        if !e.index.bodies.contains_key(&class.initializer) { continue; }
        let slots: RuleResult<HashMap<_, _>> = class.static_traits.iter().filter(|entry| matches!(entry.kind, 0 | 6))
            .map(|entry| Ok((e.name(entry.name)?, e.name(slot_type(entry)?)?))).collect();
        let slots = slots?;
        let classname = e.name(class.name)?;
        let code = e.code(class.initializer)?;
        for seq in code.windows(3) {
            let [receiver, op, write] = seq else { continue; };
            if op.name != "pushstring" || !matches!(write.name, "setproperty" | "initproperty") { continue; }
            let bytes = e.index.strings[arg(op, 0)?];
            let Ok(value) = std::str::from_utf8(bytes) else { continue; };
            if !value.contains("/images/wallpaper/") { continue; }
            let Ok(url) = Url::parse(value) else { continue; };
            let field = member(e, write)?;
            let own = match receiver.name {
                "findproperty" | "findpropstrict" => member(e, receiver)? == field,
                "getlex" => member(e, receiver)? == classname,
                _ => false,
            };
            if own && matches!(url.scheme(), "http" | "https") && url.host().is_some()
                && url.path().ends_with("/images/wallpaper/") && slots.get(&field).is_some_and(|kind| kind == "String")
            {
                e.emit("image_url", field, class, class.initializer, "static String initialized to wallpaper resource base URL", &[write.offset])?;
                e.emit("image_url_class_name", classname.clone(), class, class.initializer, "owner of typed wallpaper resource URL configuration", &[])?;
            }
        }
    }
    Ok(())
}
