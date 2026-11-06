# Toggle the HyperHud overlay (shell -> HUD side of the integration).
function hud --description 'Toggle the HyperHud overlay'
    if not command -q hyperhud
        set_color --dim
        printf 'hud: hyperhud not on PATH\n' >&2
        set_color normal
        return 1
    end
    command hyperhud --toggle
end
