//! Turns chat messages into the model's prompt with the chat template stored in the
//! GGUF file, always with "thinking" off.
//!
//! The template is rendered with MiniJinja (with Python string methods) so variables
//! such as `enable_thinking = false` reach it; llama.cpp's own template engine does not
//! take them. If a template cannot be rendered, the caller falls back to llama.cpp's
//! built-in formatter and still applies [`close_thinking`].

use minijinja::{context, Environment, Error, ErrorKind};
use scrivano_llm_protocol::Message;

/// Renders `template` for `messages`, ending with the assistant's turn opened.
///
/// # Errors
/// When the template does not compile or raises an error.
pub fn render(
    template: &str,
    messages: &[Message],
    bos_token: &str,
    eos_token: &str,
) -> Result<String, Error> {
    let mut env = Environment::new();
    minijinja_contrib::add_to_environment(&mut env);
    env.set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
    env.add_function(
        "raise_exception",
        |message: String| -> Result<String, Error> {
            Err(Error::new(ErrorKind::InvalidOperation, message))
        },
    );
    // Some templates print today's date; a fixed one keeps prompts reproducible.
    env.add_function("strftime_now", |_format: String| "13 Dec 2026".to_string());
    env.add_template("chat", template)?;
    let rendered = env.get_template("chat")?.render(context! {
        messages => minijinja::Value::from(minijinja::value::Serde(messages)),
        add_generation_prompt => true,
        enable_thinking => false,
        bos_token => bos_token,
        eos_token => eos_token,
        tools => minijinja::Value::from(()),
    })?;
    Ok(close_thinking(template, rendered))
}

/// Makes sure the assistant turn starts after an empty thinking block when the
/// template knows about `<think>`: either the template left `<think>` open (it ignored
/// `enable_thinking`), or it did not add the empty block at all. Other templates
/// (Gemma, Llama…) are returned unchanged.
pub fn close_thinking(template: &str, prompt: String) -> String {
    if !template.contains("<think>") {
        return prompt;
    }
    let trimmed = prompt.trim_end();
    if trimmed.ends_with("</think>") {
        return prompt;
    }
    if trimmed.ends_with("<think>") {
        let mut out = trimmed.to_string();
        out.push_str("\n\n</think>\n\n");
        return out;
    }
    let mut out = prompt;
    out.push_str("<think>\n\n</think>\n\n");
    out
}

/// Removes a `<think>…</think>` block a model may still write at the start of its
/// answer (and a lone closing tag).
pub fn strip_thinking(text: &str) -> &str {
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<think>") {
        return match rest.find("</think>") {
            Some(end) => rest[end + "</think>".len()..].trim_start(),
            None => "",
        };
    }
    match trimmed.find("</think>") {
        Some(end) if !trimmed[..end].contains('{') => {
            trimmed[end + "</think>".len()..].trim_start()
        }
        _ => trimmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The part of Qwen 3's template that decides the thinking block.
    const QWEN_LIKE: &str = "{%- for message in messages %}\
        {{- '<|im_start|>' + message.role + '\\n' + message.content + '<|im_end|>\\n' }}\
        {%- endfor %}{%- if add_generation_prompt %}{{- '<|im_start|>assistant\\n' }}\
        {%- if enable_thinking is defined and enable_thinking is false %}\
        {{- '<think>\\n\\n</think>\\n\\n' }}{%- endif %}{%- endif %}";

    /// A template that always opens the thinking block (ignores `enable_thinking`).
    const ALWAYS_THINKS: &str =
        "{% for m in messages %}{{ m.role }}: {{ m.content }}\n{% endfor %}\
        {% if add_generation_prompt %}assistant: <think>\n{% endif %}";

    const GEMMA_LIKE: &str = "{{ bos_token }}{% for m in messages %}<start_of_turn>\
        {{ 'model' if m.role == 'assistant' else 'user' }}\n{{ m.content | trim }}<end_of_turn>\n\
        {% endfor %}{% if add_generation_prompt %}<start_of_turn>model\n{% endif %}";

    fn chat() -> Vec<Message> {
        vec![Message::system("Eres útil."), Message::user("Hola")]
    }

    #[test]
    fn qwen_templates_get_an_empty_thinking_block() {
        let prompt = render(QWEN_LIKE, &chat(), "", "<|im_end|>").expect("render");
        assert!(prompt.starts_with("<|im_start|>system\nEres útil.<|im_end|>"));
        assert!(prompt.ends_with("<|im_start|>assistant\n<think>\n\n</think>\n\n"));
        assert_eq!(prompt.matches("<think>").count(), 1);
    }

    #[test]
    fn an_open_thinking_block_is_closed() {
        let prompt = render(ALWAYS_THINKS, &chat(), "", "").expect("render");
        assert!(
            prompt.ends_with("assistant: <think>\n\n</think>\n\n"),
            "{prompt:?}"
        );
    }

    #[test]
    fn templates_without_thinking_are_left_alone() {
        let prompt = render(GEMMA_LIKE, &chat(), "<bos>", "<eos>").expect("render");
        assert!(prompt.starts_with("<bos><start_of_turn>user\nEres útil.<end_of_turn>"));
        assert!(prompt.ends_with("<start_of_turn>model\n"));
        assert!(!prompt.contains("think"));
    }

    #[test]
    fn python_string_methods_and_raise_exception_work() {
        let template = "{% if messages[0].role != 'system' %}{{ raise_exception('no system') }}\
            {% endif %}{{ messages[1].content.strip().upper() }}|{{ 'a,b'.split(',') | length }}";
        assert_eq!(render(template, &chat(), "", "").expect("render"), "HOLA|2");
        let err = render(template, &[Message::user("x")], "", "").expect_err("raises");
        assert!(err.to_string().contains("no system"));
    }

    #[test]
    fn close_thinking_adds_the_block_when_missing() {
        let out = close_thinking("x <think> y", "<|im_start|>assistant\n".to_string());
        assert_eq!(out, "<|im_start|>assistant\n<think>\n\n</think>\n\n");
        let done = "a<think>\n\n</think>\n\n".to_string();
        assert_eq!(close_thinking("<think>", done.clone()), done);
    }

    #[test]
    fn thinking_text_is_stripped_from_answers() {
        assert_eq!(
            strip_thinking("<think>\nhmm\n</think>\n\n{\"a\":1}"),
            "{\"a\":1}"
        );
        assert_eq!(strip_thinking("razono</think>Hola"), "Hola");
        assert_eq!(strip_thinking("<think>sin fin"), "");
        assert_eq!(
            strip_thinking("{\"a\":\"</think>\"}"),
            "{\"a\":\"</think>\"}"
        );
        assert_eq!(strip_thinking("  Hola"), "Hola");
    }
}
