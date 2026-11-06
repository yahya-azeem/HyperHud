# -----------------------------------------------------
# HyperHud shell agent — plain English -> DeepSeek Harness (DSH)
# -----------------------------------------------------
# Type an English request (2+ words) at the fish prompt. If fish can't find
# a command, DSH decides: it returns one shell command to run here, or it
# carries the multi-step task out itself. Destructive commands are dropped
# on the prompt for review. Alt+Enter forces any line through the agent.
#
# Source of truth: Projects/HyperHud/shell/. These files are symlinked into
# ~/.config/fish by shell/install.sh.

# Master switch: 0 disables the handler (Alt+Enter keeps working only if
# rebound; simplest is to leave this 1).
set -q __fish_ai_enabled; or set -g __fish_ai_enabled 1

# Minimum words before a non-command line is treated as English.
set -q __fish_ai_min_words; or set -g __fish_ai_min_words 2

# Set to 1 to require confirmation for *every* generated command.
set -q __fish_ai_confirm_all; or set -g __fish_ai_confirm_all 0

# Commands/verbs that always need confirmation.
set -q __fish_ai_danger_cmds
or set -g __fish_ai_danger_cmds 'sudo|doas|rm|rmdir|mv|dd|shred|truncate|mkfs|fdisk|parted|chmod|chown|chgrp|kill|pkill|killall|reboot|shutdown|systemctl|swapoff|wipefs|blkdiscard'

# Absolute prefixes that are never auto-run.
set -q __fish_ai_danger_paths
or set -g __fish_ai_danger_paths '/etc|/usr|/boot|/var|/root|/opt|/sbin|/bin|/lib|/sys|/proc|/home'

# Dotfile/secret dirs under $HOME that always need confirmation.
set -q __fish_ai_danger_dotdirs
or set -g __fish_ai_danger_dotdirs '\.ssh|\.gnupg|\.aws|\.config|\.local|\.bashrc|\.profile|\.netrc|\.git-credentials'

# Locate the runner. This file is symlinked into ~/.config/fish/conf.d, so
# its real path is <repo>/fish/conf.d/50-ai-shell.fish.
if not set -q __fish_ai_runner
    set -l __ai_self (realpath (status --current-filename) 2>/dev/null)
    if test -n "$__ai_self"
        set -l __ai_home (dirname (dirname (dirname $__ai_self)))
        if test -x "$__ai_home/bin/dsh-shell-run"
            set -g __fish_ai_home $__ai_home
            set -g __fish_ai_runner $__ai_home/bin/dsh-shell-run
        end
    end
end
if not set -q __fish_ai_runner
    set -l __ai_which (command -s dsh-shell-run)
    and set -g __fish_ai_runner $__ai_which
end

# Alt+Enter -> shell agent, in every input mode. Covers the plain ESC-CR
# encoding and the kitty keyboard protocol form modern terminals send.
if test "$__fish_ai_enabled" != 0
    for __mode in default insert visual
        bind -M $__mode \e\r __fish_ai_accept
        bind -M $__mode \e\n __fish_ai_accept
        bind -M $__mode \e\[13\;3u __fish_ai_accept
    end
    set -e __mode
end
