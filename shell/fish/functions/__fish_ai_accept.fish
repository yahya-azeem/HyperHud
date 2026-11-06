# Alt+Enter: send the current command line to the DSH shell agent, whatever
# the first word is (so `make a directory called Test` works even though
# `make` is a real command).
function __fish_ai_accept --description 'Send the current command line to the DSH shell agent'
    set -l line (commandline)

    if test -z "$line"
        commandline -f repaint
        return
    end

    commandline -r ''

    __fish_ai_run_phrase "$line"

    if test $status -eq 1
        commandline -r "$line"
        commandline -C (string length -- "$line")
    end
end
