-- Shared holy mountain (HM) exits.
--
-- Vanilla closes an HM (kills its wand-editing zones and its leak checkers) on the machine whose
-- player walks through the exit trigger. In multiplayer every machine did that on its own, which
-- made HMs behave inconsistently:
--  * a player who left and was pulled back in (tether, teleport, falling back) could not edit
--    wands while the other player still could;
--  * leak checkers stayed alive on the machine of the player still inside, and fired on terrain
--    dug by the player who had already left (world sync), angering the gods;
--  * a dead player's AI body (it carries `player_unit`) could close the HM on its own machine.
--
-- Here an exit is broadcast instead. On the first exit every machine removes that HM's leak
-- checkers. The wand-editing zones close on every machine once every living player has left
-- (went through the exit, or is well below it).

local rpc = net.new_rpc_namespace()

local module = {}

-- A player this far below the exit trigger is considered to have left the HM.
local LEFT_BELOW_EXIT_PX = 256
-- Workshop entities further away than this belong to another HM.
local MAX_WORKSHOP_DIST_PX = 1024
local EVAL_INTERVAL_FRAMES = 30

-- temple_id -> { x = number, y = number, left = { [peer_id] = true } }
local pending = {}
-- Exit triggers that our own dead player's AI body walked into: { x = number, y = number }
local rearm = {}

--- Same as vanilla `temple_pos_to_id` in data/scripts/biomes/temple_shared.lua.
---@param x number
---@param y number
---@return string
local function temple_pos_to_id(x, y)
    local h = math.floor(y / 512)
    local w = math.floor((x + (32 * 512)) / (64 * 512))
    return tostring(w) .. "_" .. tostring(h)
end

--- Same as vanilla `temple_set_active_flag` in data/scripts/biomes/temple_shared.lua.
---@param x number
---@param y number
---@param flag string
local function temple_set_active_flag(x, y, flag)
    local workshop_aabb = EntityGetClosestWithTag(x, y, "workshop_aabb")
    if workshop_aabb ~= 0 then
        local ax, ay = EntityGetTransform(workshop_aabb)
        GlobalsSetValue("TEMPLE_ACTIVE_" .. tostring(math.floor(ax)) .. "_" .. tostring(math.floor(ay)), flag)
    end
end

---@param temple_id string
---@return boolean
local function is_collapsed(temple_id)
    return GlobalsGetValue("TEMPLE_COLLAPSED_" .. temple_id, "0") == "1"
end

--- Kills the closest entity with `tag`, but only if it belongs to this HM.
---@param x number
---@param y number
---@param tag string
local function kill_closest_near(x, y, tag)
    local ent = EntityGetClosestWithTag(x, y, tag)
    if ent == nil or ent == 0 then
        return
    end
    local ex, ey = EntityGetTransform(ent)
    local dx, dy = ex - x, ey - y
    if dx * dx + dy * dy <= MAX_WORKSHOP_DIST_PX * MAX_WORKSHOP_DIST_PX then
        EntityKill(ent)
    end
end

--- Kills the leak checkers on the same height as the exit, like vanilla workshop_exit.lua.
---@param x number
---@param y number
local function kill_areacheckers(x, y)
    for _, checker in ipairs(EntityGetInRadiusWithTag(x, y, 2048, "temple_areachecker") or {}) do
        local _, cy = EntityGetTransform(checker)
        if math.abs(y - cy) < 512 then
            EntityKill(checker)
        end
    end
end

--- Closes the HM locally: the vanilla workshop_exit.lua effects, minus the disabled visual collapse.
---@param temple_id string
---@param x number
---@param y number
local function collapse(temple_id, x, y)
    -- Vanilla kills the three closest "workshop" entities (workshop.xml, workshop_allow_mods.xml).
    for _ = 1, 3 do
        kill_closest_near(x, y, "workshop")
    end
    kill_closest_near(x, y, "workshop_show_hint")
    kill_areacheckers(x, y)
    GlobalsSetValue("TEMPLE_COLLAPSED_" .. temple_id, "1")
    temple_set_active_flag(x, y, "0")
    GameTriggerMusicFadeOutAndDequeueAll(2.0)
    GamePlaySound("data/audio/Desktop/misc.bank", "misc/temple_collapse", x - 112, y + 40)
end

---@param player_data table
---@return boolean
local function is_dead(player_data)
    if player_data.status ~= nil and player_data.status.is_alive == false then
        return true
    end
    local ent = player_data.entity
    return ent ~= nil and EntityGetIsAlive(ent) and EntityHasTag(ent, "ew_notplayer")
end

--- Whether every living, connected player has left the HM whose exit is at (x, y).
---@param state table
---@return boolean
local function everyone_left(state)
    for peer_id, player_data in pairs(ctx.players) do
        if not state.left[peer_id] and not player_data.dc and not is_dead(player_data) then
            local py = player_data.pos_y
            if peer_id == ctx.my_id and ctx.my_player.entity ~= nil and EntityGetIsAlive(ctx.my_player.entity) then
                local _, my_y = EntityGetTransform(ctx.my_player.entity)
                py = my_y
            end
            if py == nil or py <= state.y + LEFT_BELOW_EXIT_PX then
                return false
            end
        end
    end
    return true
end

rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.player_left_hm(temple_id, x, y)
    if is_collapsed(temple_id) then
        return
    end
    local state = pending[temple_id]
    if state == nil then
        state = { x = x, y = y, left = {} }
        pending[temple_id] = state
        -- The player who left no longer has leak checkers, so their digging near the HM would
        -- only anger the gods on the machines of players still inside.
        kill_areacheckers(x, y)
    end
    state.left[ctx.rpc_peer_id] = true
end

--- Called from data/scripts/buildings/workshop_exit.lua when our own player_unit hits an exit.
--- Returns true when the exit was handled here, so the script skips the vanilla local collapse.
util.add_cross_call("ew_hm_exit", function(x, y)
    if GameHasFlagRun("ew_flag_notplayer_active") then
        -- Our dead player's AI body walked into it: that is not leaving the HM.
        -- The trigger destroyed itself, so put it back once the body has moved away.
        table.insert(rearm, { x = x, y = y })
        return true
    end
    rpc.player_left_hm(temple_pos_to_id(x, y), x, y)
    return true
end)

---@param x number
---@param y number
---@return boolean
local function my_player_near(x, y)
    local ent = ctx.my_player.entity
    if ent == nil or not EntityGetIsAlive(ent) then
        return false
    end
    local px, py = EntityGetTransform(ent)
    return math.abs(px - x) < 96 and math.abs(py - y) < 96
end

function module.on_world_update()
    if GameGetFrameNum() % EVAL_INTERVAL_FRAMES ~= 7 then
        return
    end
    for temple_id, state in pairs(pending) do
        if is_collapsed(temple_id) then
            pending[temple_id] = nil
        elseif everyone_left(state) then
            collapse(temple_id, state.x, state.y)
            pending[temple_id] = nil
        end
    end
    for i = #rearm, 1, -1 do
        local r = rearm[i]
        if not my_player_near(r.x, r.y) then
            EntityLoad("data/entities/buildings/workshop_exit.xml", r.x, r.y)
            table.remove(rearm, i)
        end
    end
end

return module
