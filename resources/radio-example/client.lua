-- Two submixes: buses that the voices of other players go through. Everything else is choosing who hears you.

local RADIO, PHONE = 1, 2 -- voice targets; 0 is everyone near

-- FiveM's radio effect as it comes, and the same effect as a phone: a narrower band and no overdrive.
local radioMix = CreateAudioSubmix('radio-example:radio')
SetAudioSubmixEffectRadioFx(radioMix, 0)
SetAudioSubmixEffectParamInt(radioMix, 0, GetHashKey('default'), 1)
AddAudioSubmixOutput(radioMix, 0)

local phoneMix = CreateAudioSubmix('radio-example:phone')
SetAudioSubmixEffectRadioFx(phoneMix, 0)
SetAudioSubmixEffectParamInt(phoneMix, 0, GetHashKey('default'), 1)
SetAudioSubmixEffectParamFloat(phoneMix, 0, GetHashKey('freq_low'), 400.0)
SetAudioSubmixEffectParamFloat(phoneMix, 0, GetHashKey('freq_hi'), 2800.0)
SetAudioSubmixEffectParamFloat(phoneMix, 0, GetHashKey('fudge'), 0.0)
AddAudioSubmixOutput(phoneMix, 0)
-- The phone is at the right ear.
SetAudioSubmixOutputVolumes(phoneMix, 0, 0.15, 1.0, 0.0, 0.0, 0.0, 0.0)

local on = false
local changed = {} -- players whose voice goes through a submix

RegisterNetEvent('radio-example:state', function(state)
    on = state.on
    for _, player in ipairs(changed) do MumbleSetSubmixForServerId(player, -1) end
    changed = {}
    local function through(player, submix)
        MumbleSetSubmixForServerId(player, submix)
        changed[#changed + 1] = player
    end
    if state.call then through(state.call, phoneMix) end
    for _, player in ipairs(state.speakers) do through(player, radioMix) end

    MumbleClearVoiceTarget(RADIO)
    MumbleClearVoiceTarget(PHONE)
    for _, player in ipairs(state.members) do MumbleAddVoiceTargetPlayerByServerId(RADIO, player) end
    if state.call then MumbleAddVoiceTargetPlayerByServerId(PHONE, state.call) end
    MumbleSetVoiceTarget(on and RADIO or state.call and PHONE or 0)
end)

RegisterNetEvent('radio-example:say', function(text)
    BeginTextCommandThefeedPost('STRING')
    AddTextComponentSubstringPlayerName(text)
    EndTextCommandThefeedPostTicker(false, true)
end)

-- The key switches between the radio and who is near. Talking itself is the player's own push-to-talk key.
RegisterCommand('radiotalk', function() TriggerServerEvent('radio-example:talk', not on) end, false)
RegisterKeyMapping('radiotalk', 'Radio: talk on it or not', 'keyboard', 'B')

-- Submixes go with the resource, targets don't.
AddEventHandler('onClientResourceStop', function(name)
    if name == GetCurrentResourceName() then MumbleSetVoiceTarget(0) end
end)
