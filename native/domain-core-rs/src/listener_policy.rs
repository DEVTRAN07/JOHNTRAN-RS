use napi_derive::napi;

const NAV_WORDS: [&str; 9] = [
    "next", "prev", "previous", "back", "prevpage", "nextpage", "out", "exit", "close",
];
const MENU_NAMES: [&str; 3] = ["menu", "help", "menu2"];

fn command_nav_parts(content: &str, prefix: &str) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let text = super::trim_js(content).to_lowercase();
    let normalized_prefix = prefix.to_lowercase();
    let body = if !normalized_prefix.is_empty() && text.starts_with(&normalized_prefix) {
        super::trim_js(&text[normalized_prefix.len()..])
    } else {
        text.as_str()
    };
    body.split(super::is_js_whitespace)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_navigation_inner(command_name: &str, content: &str, prefix: &str) -> bool {
    if content.is_empty() || !MENU_NAMES.contains(&command_name) {
        return false;
    }
    let parts = command_nav_parts(content, prefix);
    if parts.len() < 2 {
        return false;
    }
    let action = parts[1].as_str();
    NAV_WORDS.contains(&action) ||
        (action.len() >= 1 && action.len() <= 2 && action.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_command_nav_inner(command_name: &str, content: &str, prefix: &str) -> bool {
    if content.is_empty() || MENU_NAMES.contains(&command_name) {
        return false;
    }
    let parts = command_nav_parts(content, prefix);
    parts.get(1).is_some_and(|action| NAV_WORDS.contains(&action.as_str()))
}

#[napi]
pub fn listener_is_navigation(command_name: String, content: String, prefix: String) -> bool {
    is_navigation_inner(&command_name, &content, &prefix)
}

#[napi]
pub fn listener_is_command_navigation(command_name: String, content: String, prefix: String) -> bool {
    is_command_nav_inner(&command_name, &content, &prefix)
}

fn should_allow_private_command_inner(is_private_message: bool, allow_private_command: bool) -> bool {
    !is_private_message || allow_private_command
}

#[napi]
pub fn listener_should_allow_private_command(
    is_private_message: bool,
    allow_private_command: bool,
) -> bool {
    should_allow_private_command_inner(is_private_message, allow_private_command)
}

fn should_execute_message_command_inner(skip_command_execution: bool) -> bool {
    !skip_command_execution
}

fn should_process_undo_event_inner(is_self_message: bool, allow_self_anti: bool) -> bool {
    !is_self_message || allow_self_anti
}

fn should_cache_incoming_message_inner(
    is_self_message: bool,
    is_group_thread: bool,
    allow_self_anti: bool,
) -> bool {
    !is_self_message || (is_group_thread && allow_self_anti)
}

fn should_replay_old_message_inner(raw_timestamp: f64, reconnect_since_ms: f64) -> bool {
    if !raw_timestamp.is_finite()
        || raw_timestamp <= 0.0
        || !reconnect_since_ms.is_finite()
    {
        return false;
    }
    let timestamp_ms = if raw_timestamp < 1_000_000_000_000.0 {
        raw_timestamp * 1000.0
    } else {
        raw_timestamp
    };
    timestamp_ms.is_finite() && timestamp_ms >= reconnect_since_ms - 5000.0
}

#[napi]
pub fn listener_should_execute_message_command(skip_command_execution: bool) -> bool {
    should_execute_message_command_inner(skip_command_execution)
}

#[napi]
pub fn listener_should_process_undo_event(
    is_self_message: bool,
    allow_self_anti: bool,
) -> bool {
    should_process_undo_event_inner(is_self_message, allow_self_anti)
}

#[napi]
pub fn listener_should_cache_incoming_message(
    is_self_message: bool,
    is_group_thread: bool,
    allow_self_anti: bool,
) -> bool {
    should_cache_incoming_message_inner(
        is_self_message,
        is_group_thread,
        allow_self_anti,
    )
}

#[napi]
pub fn listener_should_replay_old_message(
    raw_timestamp: f64,
    reconnect_since_ms: f64,
) -> bool {
    should_replay_old_message_inner(raw_timestamp, reconnect_since_ms)
}

fn can_execute_self_command_inner(is_self_message: bool, allow_self_command: bool) -> bool {
    !is_self_message || allow_self_command
}

fn compute_reconnect_delay_inner(
    attempt: f64,
    base_ms: f64,
    max_ms: f64,
    jitter_ratio: f64,
    random_value: f64,
    default_base_ms: f64,
    default_max_ms: f64,
) -> f64 {
    let attempt_value = if attempt.is_nan() || attempt == 0.0 { 1.0 } else { attempt };
    let step = attempt_value.floor().max(1.0);
    let base_value = if base_ms.is_nan() || base_ms == 0.0 { default_base_ms } else { base_ms };
    let base = base_value.max(1.0);
    let max_value = if max_ms.is_nan() || max_ms == 0.0 { default_max_ms } else { max_ms };
    let maximum = max_value.max(base);
    let jitter_value = if jitter_ratio.is_nan() || jitter_ratio == 0.0 { 0.0 } else { jitter_ratio };
    let jitter = jitter_value.max(0.0).min(0.5);
    let random = if random_value.is_nan() || random_value == 0.0 { 0.0 } else { random_value }
        .max(0.0)
        .min(1.0);
    let exponent = (step - 1.0).max(0.0).min(16.0);
    let raw = (base * 2.0_f64.powf(exponent)).min(maximum);
    let spread = (raw * jitter * random).floor();
    (raw + spread).min(maximum)
}

#[napi]
pub fn listener_can_execute_self_command(
    is_self_message: bool,
    allow_self_command: bool,
) -> bool {
    can_execute_self_command_inner(is_self_message, allow_self_command)
}

#[napi]
pub fn listener_compute_reconnect_delay(
    attempt: f64,
    base_ms: f64,
    max_ms: f64,
    jitter_ratio: f64,
    random_value: f64,
    default_base_ms: f64,
    default_max_ms: f64,
) -> f64 {
    compute_reconnect_delay_inner(
        attempt,
        base_ms,
        max_ms,
        jitter_ratio,
        random_value,
        default_base_ms,
        default_max_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_navigation_accepts_navigation_words_and_one_or_two_digit_pages() {
        assert!(is_navigation_inner("menu", "/menu next", "/"));
        assert!(is_navigation_inner("help", "!help previous", "!"));
        assert!(is_navigation_inner("menu2", "/menu2 1", "/"));
        assert!(is_navigation_inner("menu", "/menu 12", "/"));
        assert!(!is_navigation_inner("menu", "/menu 123", "/"));
        assert!(!is_navigation_inner("menu", "/menu on", "/"));
        assert!(!is_navigation_inner("scl", "/scl next", "/"));
    }

    #[test]
    fn generic_command_navigation_excludes_menu_and_requires_a_navigation_word() {
        assert!(is_command_nav_inner("scl", "/scl next", "/"));
        assert!(is_command_nav_inner("music", "!music prev", "!"));
        assert!(!is_command_nav_inner("menu", "/menu next", "/"));
        assert!(!is_command_nav_inner("scl", "/scl 2", "/"));
        assert!(!is_command_nav_inner("scl", "/scl on", "/"));
    }

    #[test]
    fn command_navigation_uses_javascript_trim_whitespace_and_prefix_rules() {
        assert!(is_navigation_inner("menu", "/menu\u{FEFF}next", "/"));
        assert!(is_navigation_inner("menu", "/menu\u{00A0}2", "/"));
        assert!(is_navigation_inner("menu", "menu next", "/"));
        assert!(!is_navigation_inner("menu", "/menu\u{0085}next", "/"));
    }

    #[test]
    fn private_command_policy_only_blocks_private_messages_when_explicitly_false() {
        assert!(should_allow_private_command_inner(false, false));
        assert!(should_allow_private_command_inner(false, true));
        assert!(!should_allow_private_command_inner(true, false));
        assert!(should_allow_private_command_inner(true, true));
    }

    #[test]
    fn command_execution_respects_only_the_explicit_skip_flag() {
        assert!(should_execute_message_command_inner(false));
        assert!(!should_execute_message_command_inner(true));
    }

    #[test]
    fn self_command_execution_requires_the_explicit_self_command_switch() {
        assert!(can_execute_self_command_inner(false, false));
        assert!(can_execute_self_command_inner(false, true));
        assert!(!can_execute_self_command_inner(true, false));
        assert!(can_execute_self_command_inner(true, true));
    }

    #[test]
    fn reconnect_delay_preserves_exponential_backoff_and_capped_jitter() {
        assert_eq!(compute_reconnect_delay_inner(1.0, 1000.0, 15000.0, 0.15, 0.5, 5000.0, 60000.0), 1075.0);
        assert_eq!(compute_reconnect_delay_inner(2.0, 1000.0, 15000.0, 0.15, 0.5, 5000.0, 60000.0), 2150.0);
        assert_eq!(compute_reconnect_delay_inner(5.0, 1000.0, 15000.0, 0.15, 0.5, 5000.0, 60000.0), 15000.0);
        assert_eq!(compute_reconnect_delay_inner(3.0, 1000.0, 15000.0, 2.0, 1.5, 5000.0, 60000.0), 6000.0);
    }

    #[test]
    fn self_undo_requires_the_explicit_anti_test_switch() {
        assert!(should_process_undo_event_inner(false, false));
        assert!(should_process_undo_event_inner(false, true));
        assert!(!should_process_undo_event_inner(true, false));
        assert!(should_process_undo_event_inner(true, true));
    }

    #[test]
    fn incoming_cache_policy_keeps_regular_messages_and_only_allows_self_group_test_messages() {
        assert!(should_cache_incoming_message_inner(false, false, false));
        assert!(should_cache_incoming_message_inner(false, true, false));
        assert!(!should_cache_incoming_message_inner(true, false, true));
        assert!(!should_cache_incoming_message_inner(true, true, false));
        assert!(should_cache_incoming_message_inner(true, true, true));
    }

    #[test]
    fn replay_policy_normalizes_second_and_millisecond_timestamps_and_keeps_boundary_inclusive() {
        let reconnect_since = 1_700_000_010_000.0;
        assert!(should_replay_old_message_inner(1_700_000_005.0, reconnect_since));
        assert!(should_replay_old_message_inner(1_700_000_005_000.0, reconnect_since));
        assert!(!should_replay_old_message_inner(1_700_000_004.999, reconnect_since));
        assert!(!should_replay_old_message_inner(0.0, reconnect_since));
        assert!(!should_replay_old_message_inner(-1.0, reconnect_since));
        assert!(!should_replay_old_message_inner(f64::NAN, reconnect_since));
        assert!(!should_replay_old_message_inner(1.0, f64::INFINITY));
    }
}
