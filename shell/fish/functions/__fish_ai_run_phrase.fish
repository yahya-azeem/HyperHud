# Run one English request through the DeepSeek Harness (DSH) shell agent.
#
# The DSH turn answers with a marker line:
#   CMD: <command>  -> run it in this shell (risky ones are pre-filled)
#   DONE: <summary> -> DSH already did the work itself; show the summary
#
# Return codes: 0 handled, 1 runner missing, 3 nothing usable.
function __fish_ai_run_phrase --argument-names phrase
    set -q phrase[1]; or return 3

    set -q __fish_ai_runner; or return 1
    test -x "$__fish_ai_runner"; or return 1

    printf '\n' >&2
    set_color --dim
    printf '🤖 dsh…\n' >&2
    set_color normal

    # stderr is left attached so the agent streams its work live; stdout is
    # captured so we can read the final CMD:/DONE: marker.
    set -l out (command "$__fish_ai_runner" "$phrase")
    set -l rc $status

    if test $rc -ne 0; and test -z "$out"
        set_color --dim
        printf '🤖 the harness did not answer.\n' >&2
        set_color normal
        return 3
    end

    # Find the first marker line.
    set -l marker ''
    for line in (string split \n -- $out)
        set -l t (string trim -- $line)
        if string match -rq '^(CMD|DONE):' -- $t
            set marker $t
            break
        end
    end

    if test -z "$marker"
        set_color --dim
        printf '%s\n' (string trim -- $out) >&2
        set_color normal
        return 3
    end

    if string match -rq '^CMD:' -- $marker
        set -l cmd (string replace -r '^CMD:\s*' '' -- $marker | string trim)
        test -z "$cmd"; and return 3

        if __fish_ai_is_risky "$cmd"; or test "$__fish_ai_confirm_all" = 1
            if not status is-interactive
                printf '%s\n' "$cmd"
                return 0
            end
            set_color yellow
            printf '⚠  needs review — press Enter to run:\n' >&2
            set_color normal
            printf '   %s\n' "$cmd" >&2
            commandline -r "$cmd"
            commandline -C (string length -- $cmd)
            return 0
        end

        set_color --dim
        printf '🐟 ' >&2
        set_color normal
        printf '%s\n' "$cmd" >&2

        set -g __fish_ai_running 1
        eval $cmd
        set -e __fish_ai_running
        return 0
    end

    # DONE: — DSH already carried it out.
    set -l summary (string replace -r '^DONE:\s*' '' -- $marker | string trim)
    set_color green
    printf '✔ %s\n' "$summary" >&2
    set_color normal
    return 0
end
