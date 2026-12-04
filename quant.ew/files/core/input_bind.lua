-- Reads the rebindable keyboard / gamepad bindings defined in settings.lua ("keybinds" category).
-- Keyboard settings hold a Key_* code, gamepad settings ("*_pad") a JOY_BUTTON_* code; "0" means
-- unbound. The "no_gamepad" setting disables every gamepad binding at once.

local InputBind = {}

-- Legacy: the ping key's default (BACKSPACE, 42) stands for the middle mouse button.
local PING_MIDDLE_MOUSE = 42

--- Parses `prefix<NAME> = <code>` lines of data/scripts/debug/keycodes.lua into code -> name.
---@param prefix string
---@return table<number, string>
local function gather_names(prefix)
    local names = {}
    local ok, content = pcall(ModTextFileGetContent, "data/scripts/debug/keycodes.lua")
    if not ok or content == nil then
        return names
    end
    for name, code in content:gmatch(prefix .. "([%w_]+) = (%d+)") do
        names[tonumber(code)] = name:upper()
    end
    return names
end

local key_names = gather_names("Key_")
local pad_names = gather_names("JOY_BUTTON_")

---@param setting_id string setting id without the "quant.ew." prefix
---@param default number
---@return number code, 0 when unbound
local function get_code(setting_id, default)
    return tonumber(ModSettingGet("quant.ew." .. setting_id)) or default
end

---@return boolean
local function gamepad_enabled()
    return not ModSettingGet("quant.ew.no_gamepad")
end

--- Whether the keyboard binding was pressed this frame.
---@param setting_id string
---@param default number
---@return boolean
function InputBind.key_just_down(setting_id, default)
    local code = get_code(setting_id, default)
    return code ~= 0 and InputIsKeyJustDown(code)
end

--- Whether the gamepad binding was pressed this frame.
---@param setting_id string
---@param default number
---@return boolean
function InputBind.pad_just_down(setting_id, default)
    if not gamepad_enabled() then
        return false
    end
    local code = get_code(setting_id, default)
    return code ~= 0 and InputIsJoystickButtonJustDown(0, code)
end

--- Whether either the keyboard or the gamepad binding of an action was pressed this frame.
--- The gamepad setting is `<setting_id>_pad`.
---@param setting_id string
---@param key_default number
---@param pad_default number
---@return boolean
function InputBind.just_down(setting_id, key_default, pad_default)
    return InputBind.key_just_down(setting_id, key_default)
        or InputBind.pad_just_down(setting_id .. "_pad", pad_default)
end

--- Ping uses a special legacy value for the middle mouse button.
---@return boolean
function InputBind.ping_just_down()
    local code = get_code("rebind_ping", PING_MIDDLE_MOUSE)
    local key = (code == PING_MIDDLE_MOUSE and InputIsMouseButtonJustDown(3))
        or (code ~= PING_MIDDLE_MOUSE and code ~= 0 and InputIsKeyJustDown(code))
    return key or InputBind.pad_just_down("rebind_ping_pad", 18)
end

--- Human readable name of a keyboard binding, e.g. "COMMA".
---@param setting_id string
---@param default number
---@return string|nil nil when unbound
function InputBind.key_name(setting_id, default)
    local code = get_code(setting_id, default)
    if code == 0 then
        return nil
    end
    return key_names[code] or tostring(code)
end

--- Human readable name of a gamepad binding, e.g. "DPAD_LEFT".
---@param setting_id string
---@param default number
---@return string|nil nil when unbound or gamepad bindings are disabled
function InputBind.pad_name(setting_id, default)
    local code = get_code(setting_id, default)
    if code == 0 or not gamepad_enabled() then
        return nil
    end
    return pad_names[code] or tostring(code)
end

return InputBind
