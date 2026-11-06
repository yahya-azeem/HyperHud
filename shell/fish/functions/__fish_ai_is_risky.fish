# Return 0 (true) if a command should be confirmed before running:
# destructive verbs, or writes into sensitive absolute paths.
# References to the current directory are ignored so normal work
# in cwd never prompts.
function __fish_ai_is_risky --argument-names cmd
    set -q cmd[1]; or return 1

    set -q __fish_ai_danger_cmds
    or set -g __fish_ai_danger_cmds 'sudo|doas|rm|rmdir|mv|dd|shred|truncate|mkfs|fdisk|parted|chmod|chown|chgrp|kill|pkill|killall|reboot|shutdown|systemctl|swapoff|wipefs|blkdiscard'

    # Normalise cwd/home references so they don't trip the path rules.
    set -l scrubbed (string replace -a -- '~/' "$HOME/" $cmd)
    set -l cwd_marker __FISH_AI_CWD__
    set scrubbed (string replace -a -- "$PWD" $cwd_marker $scrubbed)
    if test "$PWD" = "$HOME"
        set scrubbed (string replace -a -- "$HOME" $cwd_marker $scrubbed)
    end

    # Destructive verb anywhere in the line.
    if string match -rq -- "(^|[^[:alnum:]_])($__fish_ai_danger_cmds)([^[:alnum:]_]|\$)" -- $cmd
        return 0
    end

    # find -delete / xargs rm and friends.
    if string match -rq -- '(^|[^[:alnum:]_])-delete([^[:alnum:]_]|$)' -- $cmd
        return 0
    end

    # Sensitive absolute paths.
    if string match -rq -- "(^|[\s\"'=:(;&|])($__fish_ai_danger_paths)(/|[\s\"';&|)]|\$)" -- $scrubbed
        return 0
    end

    # Secret dotdirs under home, even when cwd is home.
    set -q __fish_ai_danger_dotdirs
    or set -g __fish_ai_danger_dotdirs '\.ssh|\.gnupg|\.aws|\.config|\.local|\.bashrc|\.profile|\.netrc|\.git-credentials'
    if string match -rq -- "(^|[\s\"'=:(;&|])(~/$__fish_ai_danger_dotdirs|\$HOME/$__fish_ai_danger_dotdirs|$cwd_marker/$__fish_ai_danger_dotdirs)(/|[\s\"';&|)]|\$)" -- $scrubbed
        return 0
    end

    return 1
end
