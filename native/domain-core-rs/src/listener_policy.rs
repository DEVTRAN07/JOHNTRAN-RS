use napi_derive::napi;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_execution_respects_only_the_explicit_skip_flag() {
        assert!(should_execute_message_command_inner(false));
        assert!(!should_execute_message_command_inner(true));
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
