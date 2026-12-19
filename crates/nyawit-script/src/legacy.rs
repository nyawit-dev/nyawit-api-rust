//! The legacy scripting language (`nyawit-engine`), kept running for
//! scripts written before JavaScript arrived. New scripts are JavaScript
//! with Bruno's API (see [`crate::js`]); which language a script is in is
//! decided there.

use nyawit_core::script::{Effect, ScriptError, ScriptInput};
use nyawit_engine::{HostInput, ResponseInput};

/// Runs `source` in the legacy language.
pub(crate) fn run(source: &str, input: &ScriptInput) -> Result<Vec<Effect>, ScriptError> {
    let input = HostInput {
        env_vars: input.env.clone(),
        headers: input.headers.clone(),
        cookies: input.cookies.clone(),
        body: input.body.clone(),
        url: input.url.clone(),
        response: input.response.as_ref().map(|r| ResponseInput {
            status: r.status,
            body: r.body.clone(),
        }),
    };
    let outcome = nyawit_engine::run(source, input).map_err(|e| ScriptError::new(e.to_string()))?;
    Ok(outcome.effects.into_iter().map(effect).collect())
}

fn effect(effect: nyawit_engine::Effect) -> Effect {
    match effect {
        nyawit_engine::Effect::SetEnv(name, value) => Effect::SetEnv { name, value },
        nyawit_engine::Effect::SetHeader(name, value) => Effect::SetHeader { name, value },
        nyawit_engine::Effect::SetBody(body) => Effect::SetBody(body),
        nyawit_engine::Effect::Test { name, passed } => Effect::Test {
            name,
            passed,
            error: None,
        },
        nyawit_engine::Effect::Log(text) => Effect::Log(text),
    }
}
