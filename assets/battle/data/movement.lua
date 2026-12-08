-- Height thresholds for movement over the scanned floor (planning/battle-lua.md "Floor heights,
-- walls and pathing"; SRD 5.2.1 "Climbing" p. 178, "Falling" p. 181). Heights are metres.
return {
    step_max_m = 0.3,        -- a rise up to this is an ordinary step; any drop costs nothing extra
    climb_max_m = 1.5,       -- the highest rise climbed without a climb speed
    metres_per_foot = 0.3048,
    fall_feet_per_die = 10,  -- 1d6 bludgeoning per 10 ft fallen; a drop of 10 ft or more is a fall
    fall_die = 6,
    fall_max_dice = 20,
}
