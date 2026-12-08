-- SRD 5.2.1 armor (p. 92), by the name a character sheet's equipment list gives it: its category
-- and base Armor Class. A sheet names armor only as equipment text, so rules/sheet.lua looks each
-- equipment line up here by its exact name (a file format, not a gameplay choice); a Shield gives
-- `Stats.shield`.

local M = {}

M.by_name = {
    ["Padded Armor"] = { id = "padded", category = "light", ac = 11 },
    ["Leather Armor"] = { id = "leather", category = "light", ac = 11 },
    ["Studded Leather Armor"] = { id = "studded_leather", category = "light", ac = 12 },
    ["Hide Armor"] = { id = "hide", category = "medium", ac = 12 },
    ["Chain Shirt"] = { id = "chain_shirt", category = "medium", ac = 13 },
    ["Scale Mail"] = { id = "scale_mail", category = "medium", ac = 14 },
    ["Breastplate"] = { id = "breastplate", category = "medium", ac = 14 },
    ["Half Plate Armor"] = { id = "half_plate", category = "medium", ac = 15 },
    ["Ring Mail"] = { id = "ring_mail", category = "heavy", ac = 14 },
    ["Chain Mail"] = { id = "chain_mail", category = "heavy", ac = 16 },
    ["Splint Armor"] = { id = "splint", category = "heavy", ac = 17 },
    ["Plate Armor"] = { id = "plate", category = "heavy", ac = 18 },
}

M.SHIELD = "Shield"

return M
