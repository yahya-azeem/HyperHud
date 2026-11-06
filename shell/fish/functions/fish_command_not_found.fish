# fish_command_not_found handler: hand an English request (2+ words) to the
# DeepSeek Harness shell agent. It either returns one fish command to run in
# this shell, or carries out the multi-step task itself.
#
# Only fires when the FIRST word is not a real command. For requests that
# start with a real command (make, find, ls, ...) press Alt+Enter, or use the
# `hud`/launcher surface.
function fish_command_not_found
    set -l default __fish_default_command_not_found_handler

    if not status is-interactive
        $default $argv
        return
    end

    set -q __fish_ai_min_words; or set -g __fish_ai_min_words 2
    set -q __fish_ai_enabled; or set -g __fish_ai_enabled 1

    if test "$__fish_ai_enabled" = 0
        $default $argv
        return
    end

    if set -q __fish_ai_running
        $default $argv
        return
    end

    if test (count $argv) -lt $__fish_ai_min_words
        $default $argv
        return
    end

    __fish_ai_run_phrase (string join ' ' -- $argv)

    # Fall back to the normal message only when the runner is unavailable.
    if test $status -eq 1
        $default $argv
    end
end
