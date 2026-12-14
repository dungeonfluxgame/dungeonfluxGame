#!/usr/bin/env python3
"""Museum-grade SRD 5.2.1 weapon arsenal generator: FLUX.2 Pro concept art -> Tripo H3.5 High-Poly
PBR 3D -> df-rig normalization + UV-preserving QEM Low-Poly LOD + WebP texture optimization.

Every paid API call (BFL FLUX.2 Pro and fal.ai Tripo H3.5) is appended to
`assets/battle/weapons/weapons-ledger.json` under a lock file. Failed calls are recorded and
never silently retried. Credentials (`BFL_API_KEY`, `DF_FAL_KEY`) are read from env or `.env`
in-process only and never printed or written.

Usage:
  py -3 development/battle-weapon-generate.py list
  py -3 development/battle-weapon-generate.py concept --ids greatsword longbow [--force] [--workers 6]
  py -3 development/battle-weapon-generate.py concept-sheet --ids greatsword ... --out sheet.png
  py -3 development/battle-weapon-generate.py mesh --ids greatsword [--force] [--workers 6] [--max-usd 40]
  py -3 development/battle-weapon-generate.py bake --ids greatsword [--low-tris 3000]
  py -3 development/battle-weapon-generate.py manifest
"""
import argparse
import base64
import concurrent.futures
import datetime
import io
import json
import math
import os
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
WEAPONS_DIR = ROOT / "assets" / "battle" / "weapons"
CONCEPTS_DIR = WEAPONS_DIR / "concepts"
STAGING_DIR = WEAPONS_DIR / "staging"
RAW_DIR = WEAPONS_DIR / "raw"
HIGH_DIR = WEAPONS_DIR / "high"
META_DIR = WEAPONS_DIR / "meta"
LEDGER = WEAPONS_DIR / "weapons-ledger.json"
MANIFEST = WEAPONS_DIR / "manifest.json"
BAKE_BIN = ROOT / "artifacts" / "build" / "start-s00" / "release" / "examples" / "bake_weapon.exe"

BFL_ENDPOINT = "https://api.bfl.ai/v1/flux-2-pro"
BFL_PRICE_USD = 0.04
FAL_QUEUE = "https://queue.fal.run/"
TRIPO_ENDPOINT = "tripo3d/h3.5/image-to-3d"
# Tripo H3.5 (Dec 2026): detailed texture ($0.50) + detailed geometry ($0.15) = $0.65
TRIPO_INPUT = {
    "texture": True,
    "pbr": True,
    "texture_quality": "detailed",
    "geometry_quality": "detailed",
    "face_limit": 50000,
}
TRIPO_PRICE_USD = 0.65

STYLE_VERTICAL = (
    "Wide full-length 3D asset showcase studio photograph showing the ENTIRE isolated dark-fantasy "
    "museum-grade weapon from the very bottom of the pommel/butt-cap all the way to the very top "
    "of the pointed tip, positioned upright at a subtle 25-degree three-quarter camera angle so true "
    "3D form, razor-thin beveled blade edge thickness, and round handle depth are unmistakably visible, "
    "centered in frame with generous empty flat grey space on all four sides so 100 percent of "
    "the weapon is completely visible with zero cropping. Solid uniform flat mid-grey #808080 "
    "studio background, soft even shadowless diffused studio lighting, hyper-detailed photorealistic "
    "PBR surface craftsmanship, crisp machined metal bevels, authentic wood grain, hammered steel "
    "and bronze patina, solid continuous watertight structure with no floating parts, no hands, "
    "no stand, no pedestal, no cast shadows, no text, no watermark. Subject: "
)

STYLE_HORIZONTAL = (
    "Wide full-length orthographic studio photograph showing the ENTIRE isolated dark-fantasy "
    "museum-grade ranged weapon from the very back of the stock to the very front tip/stirrup/muzzle, "
    "positioned strictly horizontal in crisp side profile facing right, centered in a wide frame with "
    "generous empty flat grey space on all four sides so 100 percent of the weapon is completely "
    "visible with zero cropping. Solid uniform flat mid-grey #808080 studio background, soft even "
    "shadowless diffused studio lighting, hyper-detailed photorealistic PBR surface craftsmanship, "
    "crisp machined metal bevels, figured walnut wood grain, engraved brass fittings, solid continuous "
    "watertight structure with no floating parts, no hands, no stand, no pedestal, no cast shadows, "
    "no text, no watermark. Subject: "
)

STYLE_3Q = (
    "Wide full-length 3D asset showcase studio photograph from an elevated 35-degree front-three-quarter "
    "camera angle so the complete 3D geometry, perpendicular bow prod wings, and thin profiles are 100 "
    "percent unmistakable, centered in a square frame with generous empty flat grey space on all four "
    "sides so nothing is cropped. Solid uniform flat mid-grey #808080 studio background, soft even "
    "shadowless diffused studio lighting, hyper-detailed photorealistic PBR surface craftsmanship, "
    "crisp machined metal bevels, figured walnut wood grain, engraved brass fittings, solid continuous "
    "watertight structure with no floating parts, no hands, no stand, no pedestal, no cast shadows, "
    "no text, no watermark. Subject: "
)

# Exhaustive 48-asset SRD 5.2.1 catalog (38 weapons + 1 shield + 9 distinct spellcasting foci/tomes).
# Zero WotC Product Identity. Every entry has canonical weapon class, SRD length_m, and inspired craft prompt.
CATALOG = [
    # --- Simple Melee (10) ---
    {
        "id": "club",
        "class": "one_handed_hafted",
        "length_m": 0.58,
        "orient": "vertical",
        "prompt": (
            "Zoomed-out full-length studio shot showing 100 percent of a compact one-handed "
            "iron-banded gnarled ashwood war cudgel club with wide empty grey margin above the "
            "rounded top dome and below the bottom ring, heavy bulbous flame-hardened wooden "
            "beating head encircled by two riveted hammered black-iron hoops studded with dome-"
            "headed antique bronze rivets, tapered contoured handle wrapped in dark stitched "
            "oxblood leather with a forged iron pommel cap"
        ),
    },
    {
        "id": "dagger",
        "class": "dagger",
        "length_m": 0.36,
        "orient": "3q",
        "prompt": (
            "Museum-grade leaf-bladed Damascus steel medieval quillon dagger hovering diagonally at a "
            "40-degree three-quarter studio showcase angle so the RAZOR-THIN single double-edged blade "
            "bevel thickness, slim S-curved antique-brass crossguard depth, spiral ebony-and-silver-"
            "wire round grip, and faceted octagonal brass pommel are unmistakably visible in 3D"
        ),
    },
    {
        "id": "greatclub",
        "class": "two_handed_hafted",
        "length_m": 1.25,
        "orient": "vertical",
        "prompt": (
            "Zoomed-out full-length studio shot showing 100 percent of a two-handed charred bog-oak "
            "siege greatclub with wide empty grey margin above the domed iron-capped top and below "
            "the bottom ferrule, massive tapered timber crushing head armored with three thick "
            "forge-welded iron hoops and short forged square iron studs, elongated two-hand shaft "
            "bound in cross-laced rawhide leather grips and a heavy iron butt ferrule"
        ),
    },
    {
        "id": "handaxe",
        "class": "one_handed_hafted",
        "length_m": 0.42,
        "orient": "vertical",
        "prompt": (
            "Classic Nordic bearded throwing handaxe hatchet seen in crisp side profile, unmistakable "
            "curved steel axe blade jutting sharply sideways to the right from the top of a curved "
            "smoked-hickory wooden axe handle, bright polished crescent cutting edge on the right "
            "and flat hammer poll on the left, dark forge-scaled cheek inlaid with brass Nordic "
            "knotwork, riveted bronze neck collar and oiled leather grip wrap near the bottom"
        ),
    },
    {
        "id": "javelin",
        "class": "thrown",
        "length_m": 1.20,
        "orient": "3q",
        "girth": [0.50, 0.50],
        "blade_base_y": 0.28,
        "prompt": (
            "Sleek ancient-heroic winged war javelin hovering diagonally at a 35-degree three-quarter "
            "studio showcase angle showing its RAZOR-THIN diamond-section forged steel leaf spearhead "
            "with twin swept bronze stabilizer lugs and etched socket collar, slender tapered waxed ash "
            "throwing shaft with braided leather balance-grip wrap at the center and pointed bronze "
            "butt-spike, 100 percent visible from tip to butt"
        ),
    },
    {
        "id": "light_hammer",
        "class": "one_handed_hafted",
        "length_m": 0.38,
        "orient": "vertical",
        "prompt": (
            "Master-smith's forged steel throwing light war hammer, compact beveled octagonal hammer "
            "head with recessed brass geometric inlays on the cheeks, curved wedge peen on the back, "
            "steel reinforcement straps riveted onto a contoured dark walnut handle with leather grip "
            "wrap and bronze pommel cap"
        ),
    },
    {
        "id": "mace",
        "class": "one_handed_hafted",
        "length_m": 0.68,
        "orient": "vertical",
        "prompt": (
            "Gothic 15th-century six-flanged tempered steel war mace, sharp sculpted trefoil-crested "
            "steel flanges radiating evenly around a forged iron core topped by a faceted finial spike, "
            "gilded brass neck collar, fluted blackened-steel tubular haft, ribbed burgundy leather grip "
            "and faceted pear-shaped steel pommel"
        ),
    },
    {
        "id": "quarterstaff",
        "class": "staff",
        "length_m": 1.75,
        "orient": "3q",
        "girth": [0.42, 0.28],
        "prompt": (
            "One single solitary slender bog-oak fighting quarterstaff floating diagonally from "
            "bottom-left to top-right across the frame, graceful thin dark seasoned oak pole with "
            "subtle wood grain, hammered antique-bronze Celtic knotwork end ferrules at each end, "
            "two slim brass dividing collars, and a stitched dark saddle-leather central hand grip"
        ),
    },
    {
        "id": "sickle",
        "class": "one_handed_blade",
        "length_m": 0.44,
        "orient": "vertical",
        "flip_primary": True,
        "prompt": (
            "Unmistakable wide semicircular C-shaped druid reaping sickle (shaped like the letter C "
            "or a crescent moon hook, NOT a straight knife), dramatically curved Damascus steel hook "
            "blade sweeping wide to the right and curving back down to a sharp pointed tip with "
            "forged spine ridge and gilded bronze collar, attached to a short curved dark walnut and "
            "stag-antler hand grip at the bottom"
        ),
    },
    {
        "id": "spear",
        "class": "polearm",
        "length_m": 1.90,
        "orient": "3q",
        "girth": [0.28, 0.30],
        "blade_base_y": 0.23,
        "prompt": (
            "Winged-lug leaf-bladed battlefield steel war spear hovering diagonally at a 35-degree "
            "three-quarter studio showcase angle showing its RAZOR-THIN symmetrical steel spearhead "
            "with raised medial ridge and forged side parrying wings, long riveted steel socket langets "
            "hugging a straight octagonal dark ash pole with stitched leather grip and conical iron "
            "butt-spike, 100 percent visible from tip to butt"
        ),
    },
    # --- Simple Ranged (4) ---
    {
        "id": "dart",
        "class": "thrown",
        "length_m": 0.26,
        "orient": "3q",
        "flip_primary": True,
        "prompt": (
            "Heavy Roman-inspired iron plumbata war dart hovering diagonally at a 35-degree three-"
            "quarter studio showcase angle, razor-sharp four-sided fluted steel bodkin armor-piercing "
            "tip mounted on a cast antique-brass weighted pear-shaped body with engraved grip rings, "
            "tapering tail shaft fitted with four rigid lacquered crimson-and-copper flight fins"
        ),
    },
    {
        "id": "light_crossbow",
        "class": "crossbow",
        "length_m": 0.78,
        "orient": "horizontal",
        "prompt": (
            "15th-century European hunting light crossbow photographed from a crisp elevated 3/4 "
            "three-quarter top-side angle so BOTH the long carved walnut stock AND the wide curved "
            "horizontal blued-steel bow prod wings with taut bowstring crossing perpendicular to the "
            "stock are 100 percent unmistakably visible, inlaid bone bolt rail, iron front foot stirrup, "
            "brass rolling-nut lock, and forged steel underside trigger lever"
        ),
    },
    {
        "id": "shortbow",
        "class": "bow",
        "length_m": 1.20,
        "orient": "3q",
        "prompt": (
            "Ornate Scythian composite horn-and-sinew recurve shortbow stave (clean open wooden bow "
            "frame ONLY, NO bowstring) hovering diagonally at a 35-degree three-quarter studio showcase "
            "angle so the curved round cross-section of its birchbark and dark water-buffalo horn "
            "double-recurve limbs, carved bone siyah tips, gilded brass wraps, and stitched oxblood "
            "leather central riser grip are 100 percent unmistakable in 3D, completely empty open air "
            "between the bow tips"
        ),
    },
    {
        "id": "sling",
        "class": "thrown",
        "length_m": 0.32,
        "orient": "vertical",
        "prompt": (
            "Clean minimal museum-grade braided oiled-leather shepherd's war sling sculpted as a "
            "compact upright U-shaped loop with nothing hanging below the pouch, two sturdy twisted "
            "dark brown leather cords extending downward from a brass-wrapped finger loop at the top "
            "into a smooth rounded brass-riveted leather cradle pouch tightly holding a single cast "
            "spherical lead sling bullet inside, clean rounded bottom edge of the leather pouch"
        ),
    },
    # --- Martial Melee (18) ---
    {
        "id": "battleaxe",
        "class": "one_handed_hafted",
        "length_m": 0.80,
        "orient": "vertical",
        "prompt": (
            "Viking-era nobleman's Damascus steel bearded battleaxe, wide sweeping crescent blade facing "
            "right with polished razor bevel, pierced trefoil cutout near the eye, bronze-inlaid cheek "
            "filigree and short rear hammer poll, steel side-langets riveted to a dark contoured ash haft "
            "with braided leather grip and bronze pommel ring"
        ),
    },
    {
        "id": "flail",
        "class": "one_handed_hafted",
        "length_m": 0.76,
        "orient": "vertical",
        "prompt": (
            "Zoomed-out full-length medieval gothic one-handed war flail with wide empty grey margin "
            "above and below, SINGLE heavy faceted spherical blackened-iron spiked striking ball at "
            "the top connected by four thick taut solid forged iron chain links to a steel swivel ring "
            "on a straight riveted ashwood handle, stitched oxblood leather lower grip ending in a "
            "simple smooth rounded antique-bronze pommel cap (no spikes or ball at the bottom)"
        ),
    },
    {
        "id": "glaive",
        "class": "polearm",
        "length_m": 2.15,
        "orient": "3q",
        "prompt": (
            "Renaissance Italian nobleman's forged steel war glaive fauchard hovering diagonally at a "
            "35-degree three-quarter studio showcase angle showing its RAZOR-THIN sweeping single-edged "
            "curved cleaver-sword polearm blade with clipped back-hook and deep fuller, engraved "
            "gilded-brass socket collar with riveted steel langets, dark octagonal ash pole with "
            "leather grip wrap and steel butt ferrule, 100 percent visible"
        ),
    },
    {
        "id": "greataxe",
        "class": "two_handed_hafted",
        "length_m": 1.38,
        "orient": "3q",
        "girth": [0.50, 0.48],
        "tip_to_max_y": True,
        "prompt": (
            "Monumental symmetrical two-handed double-bitted forged Damascus steel greataxe hovering "
            "diagonally at a 35-degree three-quarter studio showcase angle showing its RAZOR-THIN "
            "beveled twin sweeping crescent executioner blades with engraved blackened-iron recesses "
            "and central thrusting finial spike, riveted bronze-and-iron collar on a sturdy charred "
            "oak two-hand haft with double stitched leather grips, 100 percent visible"
        ),
    },
    {
        "id": "greatsword",
        "class": "two_handed_blade",
        "length_m": 1.42,
        "orient": "3q",
        "prompt": (
            "Masterwork Renaissance two-handed Zweihander greatsword hovering diagonally from bottom-left "
            "to top-right at a dramatic 40-degree three-quarter studio showcase angle so the RAZOR-THIN "
            "single diamond-section Damascus steel blade thickness (thin flat sword blade, NOT thick), "
            "slender pierced antique-brass crossguard with twin ring finials, elongated round oxblood "
            "leather and brass-wire two-hand grip, and faceted scent-stopper steel pommel are 100 "
            "percent clearly visible in 3D from pommel to acute blade tip"
        ),
    },
    {
        "id": "halberd",
        "class": "polearm",
        "length_m": 2.20,
        "orient": "3q",
        "girth": [0.55, 0.65],
        "prompt": (
            "Asymmetric 16th-century Swiss battlefield steel halberd hovering diagonally at a 35-degree "
            "three-quarter studio showcase angle showing its RAZOR-THIN single concave crescent axe "
            "blade on one side, slender downward-curved armor-piercing hooked beak on the opposite "
            "side (not a double axe), tall four-sided thrusting pike spike on top, engraved brass "
            "collar, riveted steel langets, and single straight dark walnut pole, 100 percent visible"
        ),
    },
    {
        "id": "lance",
        "class": "polearm",
        "length_m": 2.45,
        "orient": "3q",
        "prompt": (
            "Knightly tournament and heavy cavalry war lance hovering diagonally from bottom-left to "
            "top-right at a crisp 35-degree three-quarter studio showcase angle so its round tapered "
            "ashwood body carved with crimson-lacquered and burnished-gold spiral fluting, flared "
            "round conical hammered-steel vamplate hand guard above a recessed leather-wrapped grip, "
            "heavy counterweight butt, and forged four-sided steel lancehead tip are 100 percent "
            "visible in true 3D roundness"
        ),
    },
    {
        "id": "longsword",
        "class": "one_handed_blade",
        "length_m": 1.04,
        "orient": "3q",
        "prompt": (
            "Museum-grade Oakeshott Type XVIIIb knightly bastard longsword hovering diagonally from "
            "bottom-left to top-right at a crisp 40-degree three-quarter studio showcase angle so the "
            "RAZOR-THIN single diamond-section Damascus steel blade thickness (flat slender steel blade, "
            "NOT thick), slim arched cruciform steel crossguard with antique bronze inlay, round corded "
            "oxblood leather grip, and faceted fishtail steel pommel are 100 percent visible in 3D"
        ),
    },
    {
        "id": "maul",
        "class": "two_handed_hafted",
        "length_m": 1.35,
        "orient": "vertical",
        "prompt": (
            "Forge-built Gothic siege two-handed steel war maul, massive symmetrical beveled octagonal "
            "tempered-steel hammerhead with recessed engraved blackened-iron side panels, central top "
            "pyramidal finial spike, heavy riveted steel reinforcement straps embracing a thick charred "
            "ash two-hand haft with double stitched leather grips and iron pommel"
        ),
    },
    {
        "id": "morningstar",
        "class": "one_handed_hafted",
        "length_m": 0.78,
        "orient": "vertical",
        "prompt": (
            "Brutal medieval forged blackened-steel spiked morningstar, heavy solid iron-sheathed head "
            "crowned with radial rows of sharp four-sided hand-forged steel spikes and a tall central "
            "top thrusting spike, heavy riveted brass collar, solid dark oak haft reinforced with steel "
            "straps, stitched leather grip and flared iron pommel"
        ),
    },
    {
        "id": "pike",
        "class": "polearm",
        "length_m": 2.50,
        "orient": "3q",
        "prompt": (
            "Tercios infantry formation war pike hovering diagonally at a 35-degree three-quarter "
            "studio showcase angle showing its slender RAZOR-THIN diamond-section forged steel leaf "
            "blade with central ridge, extra-long riveted steel cheek langets extending down a "
            "straight dark ashwood shaft with subtle brass bands and steel butt spike, 100 percent visible"
        ),
    },
    {
        "id": "rapier",
        "class": "one_handed_blade",
        "length_m": 1.06,
        "orient": "3q",
        "prompt": (
            "Venetian Baroque duelist's swept-hilt steel rapier hovering diagonally from bottom-left "
            "to top-right at a crisp 40-degree three-quarter studio showcase angle so the ultra-slender "
            "thin tapering hexagonal polished steel thrusting blade, intricate 3D forged swept-hilt "
            "steel basket bars and pierced cup guard with gold damascene, braided silver-wire grip, "
            "and fluted ovoid pommel are 100 percent visible in 3D from pommel to pointed tip"
        ),
    },
    {
        "id": "scimitar",
        "class": "one_handed_blade",
        "length_m": 0.86,
        "orient": "3q",
        "prompt": (
            "Royal Persian shamshir curved Damascus steel scimitar hovering diagonally from bottom-left "
            "to top-right at a crisp 35-degree three-quarter studio showcase angle so the RAZOR-THIN "
            "sweeping crescent single-edged watered Damascus steel blade with gilded spine arabesque, "
            "slim gilded-brass S-curved quillon guard, contoured horn grip and antique-brass lion-crest "
            "pommel are 100 percent visible in 3D from pommel to tip"
        ),
    },
    {
        "id": "shortsword",
        "class": "one_handed_blade",
        "length_m": 0.68,
        "orient": "3q",
        "prompt": (
            "Classical bronze-and-Damascus arming shortsword gladius hovering diagonally from bottom-left "
            "to top-right at a crisp 40-degree three-quarter studio showcase angle so the RAZOR-THIN "
            "leaf-shaped double-edged steel blade bevels and medial ridge, slim sculpted antique-brass "
            "guard plate, ribbed bone-and-leather grip, and spherical brass pommel are 100 percent "
            "visible in 3D from pommel to acute tip"
        ),
    },
    {
        "id": "trident",
        "class": "polearm",
        "length_m": 1.95,
        "orient": "3q",
        "prompt": (
            "Sea-forged oxidized-bronze and tempered-steel barbed war trident hovering diagonally at a "
            "35-degree three-quarter studio showcase angle showing its RAZOR-THIN fluted central steel "
            "spear prong flanked by twin gracefully curved barbed outer tines emerging from a sculpted "
            "wave-scroll bronze crossbar and collared socket, mounted on a straight dark weathered "
            "ironwood shaft with bronze grip rings and pointed butt cap, 100 percent visible"
        ),
    },
    {
        "id": "warhammer",
        "class": "one_handed_hafted",
        "length_m": 0.78,
        "orient": "vertical",
        "prompt": (
            "Authentic Gothic knight's one-handed steel bec-de-corbin warhammer (no axe blade), "
            "forged square four-prong toothed steel hammerhead face on the left side, slender "
            "curved downward-angled square-section armor-piercing crow's-beak spike on the right side, "
            "short diamond top finial spike, gilded brass neck collar, steel side-langets riveted to a "
            "dark walnut haft with stitched leather grip and steel pommel"
        ),
    },
    {
        "id": "war_pick",
        "class": "one_handed_hafted",
        "length_m": 0.74,
        "orient": "vertical",
        "prompt": (
            "Authentic Eastern European horseman's forged steel war pick nadziak with a clean low "
            "flat top crown (no tall top blade or bayonet), long gracefully curved square-section "
            "armor-piercing blackened steel beak tapering to a sharp point protruding right, compact "
            "flat octagonal hammer poll counterweight protruding left, etched brass eye collar, "
            "straight dark walnut haft with stitched leather grip and forged iron pommel cap"
        ),
    },
    {
        "id": "whip",
        "class": "one_handed_blade",
        "length_m": 0.36,
        "orient": "3q",
        "prompt": (
            "Masterwork braided dark oxblood-and-espresso leather adventurer's bullwhip photographed "
            "from an elevated 35-degree three-quarter studio angle showing its round cylindrical "
            "plaited leather cord cross-section (round braided rope-like whip, NOT a flat ribbon), "
            "sturdy diamond-plaited leather handle with antique-brass ferrule collar and wrist loop "
            "leading into a gracefully coiled thick braided leather lash loop, 100 percent visible"
        ),
    },
    # --- Martial Ranged (6) ---
    {
        "id": "blowgun",
        "class": "wand",
        "length_m": 0.70,
        "orient": "3q",
        "prompt": (
            "Hunter's lacquered dark smoked-bamboo and burnished-brass blowgun tube hovering diagonally "
            "from bottom-left to top-right at a crisp 35-degree three-quarter studio showcase angle "
            "showing its clean round cylindrical hollow bamboo barrel wrapped with waxed-sinew and "
            "engraved antique-brass rings, flared carved-bone mouthpiece at the lower-left end, and "
            "simple brass muzzle collar at the upper-right end, 100 percent visible"
        ),
    },
    {
        "id": "hand_crossbow",
        "class": "crossbow",
        "length_m": 0.42,
        "orient": "3q",
        "prompt": (
            "Compact medieval one-handed assassin's pistol hand crossbow (short wooden pistol grip "
            "handle ONLY, NO rear rifle stock), short dark ebony body with inlaid bone bolt channel "
            "pointing toward front-right, wide curved tempered-steel bow prod wings mounted sideways "
            "across the front nose with taut bowstring pulled back to the brass trigger nut, engraved "
            "antique-brass trigger guard and front stirrup ring"
        ),
    },
    {
        "id": "heavy_crossbow",
        "class": "crossbow",
        "length_m": 0.92,
        "orient": "horizontal",
        "prompt": (
            "Medieval siege arbalest heavy crossbow photographed from a crisp elevated 3/4 three-"
            "quarter top-side angle so BOTH the heavy inlaid walnut-and-bone tiller stock with geared "
            "brass windlass rack AND the massive wide curved horizontal forged blued-steel bow prod "
            "wings with thick braided bowstring crossing perpendicular to the stock are 100 percent "
            "unmistakably visible, heavy forged steel front foot stirrup and underside trigger lever"
        ),
    },
    {
        "id": "longbow",
        "class": "bow",
        "length_m": 1.68,
        "orient": "3q",
        "girth": [0.26, 0.30],
        "bow_tips_to_bounds": True,
        "prompt": (
            "Ornate English elven-inspired laminated golden-yew war longbow stave (clean open single "
            "curved wooden bow frame ONLY, NO bowstring, NO arrow, NO second rod) hovering diagonally "
            "at a 35-degree three-quarter studio showcase angle, slender gracefully curved golden "
            "heartwood yew limbs with carved dark horn tip nocks, antique brass filigree limb wraps, "
            "and a stitched oxblood leather central riser grip, completely empty open grey air between "
            "the two curved bow tips"
        ),
    },
    {
        "id": "musket",
        "class": "crossbow",
        "length_m": 1.18,
        "orient": "horizontal",
        "roll_z_deg": 90.0,
        "flip_primary": True,
        "prompt": (
            "17th-century Renaissance master-engraved flintlock heavy cavalry musket in strict "
            "horizontal side profile facing right, long octagonal blued-Damascus steel barrel, ornate "
            "cast-brass flintlock hammer plate and scrolled trigger guard, richly figured dark walnut "
            "full stock with brass barrel bands, buttplate and fitted wooden ramrod underneath"
        ),
    },
    {
        "id": "pistol",
        "class": "crossbow",
        "length_m": 0.34,
        "orient": "horizontal",
        "roll_z_deg": -90.0,
        "flip_primary": True,
        "prompt": (
            "Baroque duelist's black-powder flintlock pistol in strict horizontal side profile facing "
            "right, subtly flared octagonal Damascus-etched steel barrel with brass sight bead, "
            "intricately engraved gilded-brass lockplate, cock and trigger guard, carved dark burl-"
            "walnut grip terminating in a heavy cast-brass lion-pommel butt cap"
        ),
    },
    # --- Shield (1) ---
    {
        "id": "shield",
        "class": "shield",
        "length_m": 0.76,
        "orient": "vertical",
        "prompt": (
            "Battle-worn knight's curved heater shield standing upright facing straight forward, "
            "seasoned dark oak plank face reinforced with a riveted hammered blackened-steel outer rim "
            "with subtle sword notches, domed forged-steel central umbo boss framed by embossed antique "
            "gilded-bronze sunburst filigree and recessed crimson-lacquered heraldic panels"
        ),
    },
    # --- Distinct Spellcasting Foci & Tomes (9) ---
    {
        "id": "wand",
        "class": "wand",
        "length_m": 0.38,
        "orient": "3q",
        "prompt": (
            "Artisan spellcaster's spiral-carved bog-oak and gilded-brass arcane conduit wand hovering "
            "diagonally from bottom-left to top-right at a crisp 35-degree three-quarter studio "
            "showcase angle so its slender round cylindrical twisted dark hardwood shaft inlaid with "
            "silver channels, sculpted brass filigree hand collar, and faceted glowing amber-quartz "
            "crystal tip cradled in brass prongs are 100 percent visible in true 3D roundness"
        ),
    },
    {
        "id": "arcane_focus_staff",
        "class": "staff",
        "length_m": 1.75,
        "orient": "vertical",
        "prompt": (
            "Grand wizard's astral ebony-and-brass arcane focus staff, fluted blackened-ebony stave "
            "inlaid with antique brass meridian bands and stitched midnight-blue leather grip, crowned "
            "at the top by solid interlocking engraved brass armillary rings firmly cradling a faceted "
            "deep sapphire-quartz prism crystal in the center"
        ),
    },
    {
        "id": "druidic_focus_wooden_staff",
        "class": "staff",
        "length_m": 1.75,
        "orient": "vertical",
        "prompt": (
            "Ancient forest-keeper's twisted living-root ironwood druidic focus staff, organically "
            "gnarled dark hardwood stave bound with verdigris-patinated bronze rings and woven bark "
            "cord grip, branching upward into sculpted twin stag-antler crown tines cradling a raw "
            "golden amber resin stone"
        ),
    },
    {
        "id": "arcane_focus_rod",
        "class": "wand",
        "length_m": 0.42,
        "orient": "vertical",
        "prompt": (
            "Ceremonial hexagonal blackened-bronze and polished-obsidian arcane scepter rod, heavy "
            "precision-machined metallic conduit bar with fluted antique-silver grip ribs, recessed "
            "geometric gold inlays, and twin faceted pyramidal obsidian finials capped in ornate "
            "pierced brass collars"
        ),
    },
    {
        "id": "arcane_focus_crystal",
        "class": "wand",
        "length_m": 0.24,
        "orient": "vertical",
        "prompt": (
            "Handheld sculpted raw amethyst-and-smoky-quartz arcane resonance crystal focus, dramatic "
            "elongated hexagonal mineral crystal cluster with sharp translucent facets and internal "
            "veining, firmly gripped at the base in a sculpted blackened-silver dragon-claw chalice "
            "handle with subtle brass filigree"
        ),
    },
    {
        "id": "arcane_focus_orb",
        "class": "wand",
        "length_m": 0.24,
        "orient": "vertical",
        "prompt": (
            "Diviner's handheld obsidian-and-celestial-glass arcane scrying orb focus, glossy deep "
            "indigo-black mineral sphere with subtle golden starfield veining cradled tightly inside "
            "a thick engraved antique-brass meridian astrolabe ring cage atop a short flared leather-"
            "wrapped bronze pedestal grip"
        ),
    },
    {
        "id": "holy_symbol_reliquary",
        "class": "wand",
        "length_m": 0.24,
        "orient": "vertical",
        "prompt": (
            "Gothic cathedral gilded-bronze and carved-ivory holy symbol sanctuary reliquary focus, "
            "ornate architectural sunburst medallion with pierced lancet filigree arches, a faceted "
            "crimson garnet cabochon set at the heart, mounted atop a short fluted brass ceremonial "
            "hand-grip with pommel ring"
        ),
    },
    {
        "id": "druidic_focus_sprig_of_mistletoe",
        "class": "wand",
        "length_m": 0.26,
        "orient": "vertical",
        "prompt": (
            "Sacred artisan gilded-copper and carved-jade druidic mistletoe talisman sprig, thick "
            "sculpted dark oak twig bouquet with crisp sculpted olive-green mistletoe leaves and "
            "clusters of lustrous pearlescent white berries, firmly bound at the stem with hammered "
            "copper wire and waxed hemp twine into a compact handheld focus"
        ),
    },
    {
        "id": "spellbook",
        "class": "shield",
        "length_m": 0.30,
        "orient": "vertical",
        "prompt": (
            "Heavy ancient wizard's arcane grimoire spellbook standing upright facing straight forward, "
            "thick distressed oxblood-and-espresso calfskin leather cover with raised spine ribs, "
            "ornate cast-brass corner protector bosses, embossed gilded geometric astrolabe centerpiece "
            "inlaid with a dark sapphire cabochon, aged gilded parchment page block, and hinged brass clasps"
        ),
    },
]

CATALOG_BY_ID = {item["id"]: item for item in CATALOG}

# Map all 52 SRD_WEAPON_SPECS IDs to our 48 bespoke meshes (zero weapon-to-different-weapon aliases!).
SRD_SPECS_ORDER = [
    # Simple melee (10)
    ("club", "club", "one_handed_hafted", 0.58, None, None),
    ("dagger", "dagger", "dagger", 0.36, None, None),
    ("greatclub", "greatclub", "two_handed_hafted", 1.25, None, -0.36),
    ("handaxe", "handaxe", "one_handed_hafted", 0.42, None, None),
    ("javelin", "javelin", "thrown", 1.20, None, None),
    ("light_hammer", "light_hammer", "one_handed_hafted", 0.38, None, None),
    ("mace", "mace", "one_handed_hafted", 0.68, None, None),
    ("quarterstaff", "quarterstaff", "staff", 1.75, None, -0.42),
    ("sickle", "sickle", "one_handed_blade", 0.44, None, None),
    ("spear", "spear", "polearm", 1.90, None, -0.55),
    # Simple ranged (4)
    ("dart", "dart", "thrown", 0.26, None, None),
    ("light_crossbow", "light_crossbow", "crossbow", 0.78, None, 0.22),
    ("shortbow", "shortbow", "bow", 1.20, None, None),
    ("sling", "sling", "thrown", 0.32, None, None),
    # Martial melee (18)
    ("battleaxe", "battleaxe", "one_handed_hafted", 0.80, None, None),
    ("flail", "flail", "one_handed_hafted", 0.76, None, None),
    ("glaive", "glaive", "polearm", 2.15, None, -0.55),
    ("greataxe", "greataxe", "two_handed_hafted", 1.38, None, -0.36),
    ("greatsword", "greatsword", "two_handed_blade", 1.42, None, -0.18),
    ("halberd", "halberd", "polearm", 2.20, None, -0.55),
    ("lance", "lance", "polearm", 2.45, None, -0.55),
    ("longsword", "longsword", "one_handed_blade", 1.04, None, None),
    ("maul", "maul", "two_handed_hafted", 1.35, None, -0.36),
    ("morningstar", "morningstar", "one_handed_hafted", 0.78, None, None),
    ("pike", "pike", "polearm", 2.50, None, -0.55),
    ("rapier", "rapier", "one_handed_blade", 1.06, None, None),
    ("scimitar", "scimitar", "one_handed_blade", 0.86, None, None),
    ("shortsword", "shortsword", "one_handed_blade", 0.68, None, None),
    ("trident", "trident", "polearm", 1.95, None, -0.55),
    ("warhammer", "warhammer", "one_handed_hafted", 0.78, None, None),
    ("war_pick", "war_pick", "one_handed_hafted", 0.74, None, None),
    ("whip", "whip", "one_handed_blade", 0.36, None, None),
    # Martial ranged (6)
    ("blowgun", "blowgun", "wand", 0.70, None, None),
    ("hand_crossbow", "hand_crossbow", "crossbow", 0.42, None, 0.22),
    ("heavy_crossbow", "heavy_crossbow", "crossbow", 0.92, None, 0.22),
    ("longbow", "longbow", "bow", 1.68, None, None),
    ("musket", "musket", "crossbow", 1.18, None, 0.22),
    ("pistol", "pistol", "crossbow", 0.34, None, 0.22),
    # Shield (1)
    ("shield", "shield", "shield", 0.76, None, None),
    # Spellcasting foci & tomes (13)
    ("wand", "wand", "wand", 0.38, None, None),
    ("arcane_focus_staff", "arcane_focus_staff", "staff", 1.75, None, -0.42),
    ("druidic_focus_wooden_staff", "druidic_focus_wooden_staff", "staff", 1.75, None, -0.42),
    ("arcane_focus_wand", "wand", "wand", 0.38, None, None),
    ("druidic_focus_yew_wand", "wand", "wand", 0.38, None, None),
    ("arcane_focus_rod", "arcane_focus_rod", "wand", 0.42, None, None),
    ("arcane_focus_crystal", "arcane_focus_crystal", "wand", 0.24, None, None),
    ("arcane_focus_orb", "arcane_focus_orb", "wand", 0.24, None, None),
    ("holy_symbol_reliquary", "holy_symbol_reliquary", "wand", 0.24, None, None),
    ("holy_symbol_amulet", "holy_symbol_reliquary", "wand", 0.24, None, None),
    ("holy_symbol_emblem", "holy_symbol_reliquary", "wand", 0.24, None, None),
    ("druidic_focus_sprig_of_mistletoe", "druidic_focus_sprig_of_mistletoe", "wand", 0.26, None, None),
    ("spellbook", "spellbook", "shield", 0.30, None, None),
]

_LEDGER_LOCK = threading.Lock()


def read_env_key(*names):
    for name in names:
        if os.environ.get(name):
            return os.environ[name]
    env = ROOT / ".env"
    if env.is_file():
        for line in env.read_text(encoding="utf-8").splitlines():
            k, _, v = line.partition("=")
            if k.strip() in names and v.strip():
                return v.strip().strip('"').strip("'")
    sys.exit(f"missing credential in env or .env: {', '.join(names)}")


def record_ledger(entry):
    with _LEDGER_LOCK:
        WEAPONS_DIR.mkdir(parents=True, exist_ok=True)
        ledger = json.loads(LEDGER.read_text(encoding="utf-8")) if LEDGER.is_file() else {"calls": []}
        ledger["calls"].append(entry)
        LEDGER.write_text(json.dumps(ledger, indent=2) + "\n", encoding="utf-8", newline="\n")


def http_json(url, headers, body=None, timeout=120):
    data = None if body is None else json.dumps(body).encode("utf-8")
    req = urllib.request.Request(url, data=data, method="POST" if data is not None else "GET")
    for k, v in headers.items():
        req.add_header(k, v)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def download_bytes(url, timeout=180):
    req = urllib.request.Request(url, headers={"User-Agent": "DungeonFlux-WeaponGen/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def concept_dimensions(item):
    if item["orient"] == "horizontal":
        return 1408, 768
    if item["orient"] == "3q":
        return 1024, 1024
    if item["id"] in (
        "shield",
        "spellbook",
        "arcane_focus_orb",
        "arcane_focus_crystal",
        "holy_symbol_reliquary",
        "druidic_focus_sprig_of_mistletoe",
        "sling",
        "sickle",
    ):
        return 1024, 1024
    return 768, 1408


def generate_one_concept(item, bfl_key, force=False, seed=None):
    wid = item["id"]
    out = CONCEPTS_DIR / f"{wid}.png"
    if out.is_file() and not force:
        return wid, "skipped", str(out)
    CONCEPTS_DIR.mkdir(parents=True, exist_ok=True)
    if item["orient"] == "horizontal":
        prefix = STYLE_HORIZONTAL
    elif item["orient"] == "3q":
        prefix = STYLE_3Q
    else:
        prefix = STYLE_VERTICAL
    full_prompt = prefix + item["prompt"]
    w, h = concept_dimensions(item)
    payload = {
        "prompt": full_prompt,
        "width": w,
        "height": h,
        "output_format": "png",
    }
    if seed is not None:
        payload["seed"] = seed

    entry = {
        "stage": "concept",
        "id": wid,
        "endpoint": BFL_ENDPOINT,
        "price_usd": BFL_PRICE_USD,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    started = time.monotonic()
    try:
        headers = {"accept": "application/json", "x-key": bfl_key}
        submitted = http_json(BFL_ENDPOINT, headers, payload)
        entry["request_id"] = submitted.get("id")
        poll_url = submitted["polling_url"]
        while True:
            polled = http_json(poll_url, headers)
            status = polled.get("status")
            if status == "Ready":
                sample_url = polled["result"]["sample"]
                img_bytes = download_bytes(sample_url)
                out.write_bytes(img_bytes)
                entry.update(outcome="ok", took_s=round(time.monotonic() - started, 1), file=str(out.relative_to(ROOT)))
                record_ledger(entry)
                return wid, "ok", f"{entry['took_s']}s"
            if status in ("Error", "Failed", "Request Moderated", "Content Moderated", "Task not found"):
                raise RuntimeError(f"BFL status={status}: {polled}")
            if time.monotonic() - started > 180:
                raise TimeoutError(f"BFL timeout status={status}")
            time.sleep(0.8)
    except urllib.error.HTTPError as err:
        detail = err.read()[:300].decode("utf-8", errors="replace")
        entry.update(outcome="failed", error=f"HTTP {err.code}: {detail}")
        record_ledger(entry)
        return wid, "failed", entry["error"]
    except Exception as err:
        entry.update(outcome="failed", error=str(err))
        record_ledger(entry)
        return wid, "failed", str(err)


def select_tripo_pbr_url(result):
    for key in ("pbr_model", "model_mesh", "base_model"):
        asset = result.get(key)
        if isinstance(asset, dict) and asset.get("url"):
            return key, asset["url"]
    urls = result.get("model_urls")
    if isinstance(urls, dict):
        for key in ("pbr_model", "glb", "model"):
            val = urls.get(key)
            if isinstance(val, str) and val.startswith("http"):
                return f"model_urls.{key}", val
            if isinstance(val, dict) and val.get("url"):
                return f"model_urls.{key}", val["url"]
    raise RuntimeError(f"no downloadable GLB url in Tripo response keys={list(result.keys())}")


def generate_one_mesh(item, fal_key, force=False):
    wid = item["id"]
    out = RAW_DIR / f"{wid}.glb"
    if out.is_file() and not force:
        return wid, "skipped", str(out)
    concept = CONCEPTS_DIR / f"{wid}.png"
    if not concept.is_file():
        return wid, "failed", f"missing concept {concept}"
    RAW_DIR.mkdir(parents=True, exist_ok=True)
    uri = "data:image/png;base64," + base64.b64encode(concept.read_bytes()).decode("ascii")
    body = {"image_url": uri, **TRIPO_INPUT}
    entry = {
        "stage": "mesh",
        "id": wid,
        "endpoint": TRIPO_ENDPOINT,
        "price_usd": TRIPO_PRICE_USD,
        "input": TRIPO_INPUT,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    started = time.monotonic()
    headers = {"Authorization": f"Key {fal_key}"}
    try:
        queued = http_json(FAL_QUEUE + TRIPO_ENDPOINT, headers, body)
        entry["request_id"] = queued.get("request_id")
        while True:
            st = http_json(queued["status_url"], headers)
            status = st.get("status")
            if status == "COMPLETED":
                break
            if status in ("FAILED", "CANCELLED"):
                raise RuntimeError(f"fal status={status}: {st}")
            if time.monotonic() - started > 900:
                raise TimeoutError(f"fal timeout status={status}")
            time.sleep(4.0)
        result = http_json(queued["response_url"], headers)
        asset_key, glb_url = select_tripo_pbr_url(result)
        glb_bytes = download_bytes(glb_url, timeout=240)
        out.write_bytes(glb_bytes)
        entry.update(
            outcome="ok",
            asset_key=asset_key,
            bytes=len(glb_bytes),
            took_s=round(time.monotonic() - started, 1),
            file=str(out.relative_to(ROOT)),
        )
        record_ledger(entry)
        return wid, "ok", f"{asset_key} {len(glb_bytes)//1024}KB in {entry['took_s']}s"
    except urllib.error.HTTPError as err:
        detail = err.read()[:300].decode("utf-8", errors="replace")
        entry.update(outcome="failed", error=f"HTTP {err.code}: {detail}")
        record_ledger(entry)
        return wid, "failed", entry["error"]
    except Exception as err:
        entry.update(outcome="failed", error=str(err))
        record_ledger(entry)
        return wid, "failed", str(err)


def reencode_glb_textures_webp(glb_path: Path, max_px: int, quality_color: int, quality_data: int):
    """Resize/re-encode embedded GLB textures to WebP while preserving every PBR channel & glTF chunk."""
    raw = glb_path.read_bytes()
    jlen = struct.unpack_from("<I", raw, 12)[0]
    gltf = json.loads(raw[20 : 20 + jlen].decode("utf-8"))
    bin_header = 20 + jlen
    blen = struct.unpack_from("<I", raw, bin_header)[0]
    old_bin = raw[bin_header + 8 : bin_header + 8 + blen]

    images = gltf.get("images") or []
    if not images:
        return

    # Identify which image indices are baseColor (sRGB) vs linear data (normal / metallicRoughness / AO)
    color_imgs = set()
    texs = gltf.get("textures") or []
    for mat in gltf.get("materials") or []:
        pbr = mat.get("pbrMetallicRoughness") or {}
        if "baseColorTexture" in pbr:
            ti = pbr["baseColorTexture"]["index"]
            if ti < len(texs) and "source" in texs[ti]:
                color_imgs.add(texs[ti]["source"])
        if "emissiveTexture" in mat:
            ti = mat["emissiveTexture"]["index"]
            if ti < len(texs) and "source" in texs[ti]:
                color_imgs.add(texs[ti]["source"])

    img_bv_set = {im["bufferView"] for im in images if "bufferView" in im}
    new_bin = bytearray()
    new_bvs = []
    for bvi, bv in enumerate(gltf["bufferViews"]):
        off = bv.get("byteOffset", 0)
        ln = bv["byteLength"]
        chunk = old_bin[off : off + ln]
        if bvi in img_bv_set:
            img_idx = next(i for i, im in enumerate(images) if im.get("bufferView") == bvi)
            im = Image.open(io.BytesIO(chunk))
            if max(im.size) > max_px:
                im = im.resize((max_px, max_px), Image.Resampling.LANCZOS)
            buf = io.BytesIO()
            q = quality_color if img_idx in color_imgs else quality_data
            im.save(buf, format="WEBP", quality=q, method=4)
            chunk = buf.getvalue()
            images[img_idx]["mimeType"] = "image/webp"
        while len(new_bin) % 4 != 0:
            new_bin.append(0)
        new_off = len(new_bin)
        new_bin.extend(chunk)
        nbv = dict(bv)
        nbv["byteOffset"] = new_off
        nbv["byteLength"] = len(chunk)
        new_bvs.append(nbv)

    while len(new_bin) % 4 != 0:
        new_bin.append(0)
    gltf["bufferViews"] = new_bvs
    gltf["buffers"][0]["byteLength"] = len(new_bin)

    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "
    total_len = 12 + 8 + len(json_bytes) + 8 + len(new_bin)
    out = bytearray()
    out += struct.pack("<III", 0x46546C67, 2, total_len)
    out += struct.pack("<II", len(json_bytes), 0x4E4F534A)
    out += json_bytes
    out += struct.pack("<II", len(new_bin), 0x004E4942)
    out += new_bin
    tmp = glb_path.with_suffix(".tmp.glb")
    tmp.write_bytes(bytes(out))
    for _ in range(10):
        try:
            os.replace(tmp, glb_path)
            break
        except PermissionError:
            time.sleep(0.1)
    else:
        os.replace(tmp, glb_path)


def bake_one(item, low_tris=3000, high_px=2048, low_px=1024, staging=False):
    wid = item["id"]
    raw_path = RAW_DIR / f"{wid}.glb"
    if not raw_path.is_file():
        return wid, "skipped", "no raw GLB"
    if staging:
        high_dir = STAGING_DIR / "high"
        low_dir = STAGING_DIR / "low"
        meta_dir = STAGING_DIR / "meta"
    else:
        high_dir = HIGH_DIR
        low_dir = WEAPONS_DIR
        meta_dir = META_DIR
    high_dir.mkdir(parents=True, exist_ok=True)
    low_dir.mkdir(parents=True, exist_ok=True)
    meta_dir.mkdir(parents=True, exist_ok=True)
    high_out = high_dir / f"{wid}.glb"
    low_out = low_dir / f"{wid}.glb"
    meta_out = meta_dir / f"{wid}.json"
    cmd = [
        str(BAKE_BIN),
        "--in", str(raw_path),
        "--id", wid,
        "--class", item["class"],
        "--length", str(item["length_m"]),
        "--high-out", str(high_out),
        "--low-out", str(low_out),
        "--low-tris", str(low_tris),
        "--meta-out", str(meta_out),
    ]
    if item.get("roll_z_deg"):
        cmd.extend(["--roll-z-deg", str(item["roll_z_deg"])])
    if item.get("flip_primary"):
        cmd.append("--flip-primary")
    res = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
    if res.returncode != 0:
        return wid, "failed", res.stderr.strip() or res.stdout.strip()
    reencode_glb_textures_webp(high_out, high_px, quality_color=92, quality_data=95)
    reencode_glb_textures_webp(low_out, low_px, quality_color=88, quality_data=92)
    return wid, "ok", f"{res.stdout.strip()} | webp high={high_out.stat().st_size//1024}KB low={low_out.stat().st_size//1024}KB"


def build_concept_sheet(ids, out_path, cols=4, tile=384):
    rows = math.ceil(len(ids) / cols)
    sheet = Image.new("RGB", (cols * tile, rows * tile), (16, 18, 24))
    draw = ImageDraw.Draw(sheet)
    inner = tile - 8
    for idx, wid in enumerate(ids):
        r, c = divmod(idx, cols)
        p = CONCEPTS_DIR / f"{wid}.png"
        draw.rectangle([c * tile + 4, r * tile + 4, c * tile + tile - 5, r * tile + tile - 5], fill=(40, 42, 48))
        if p.is_file():
            im = Image.open(p).convert("RGB")
            scale = min(inner / im.width, inner / im.height)
            nw, nh = max(1, int(im.width * scale)), max(1, int(im.height * scale))
            im = im.resize((nw, nh), Image.Resampling.LANCZOS)
            ox = c * tile + 4 + (inner - nw) // 2
            oy = r * tile + 4 + (inner - nh) // 2
            sheet.paste(im, (ox, oy))
        draw.rectangle([c * tile + 4, r * tile + 4, c * tile + 230, r * tile + 26], fill=(12, 14, 20))
        draw.text((c * tile + 10, r * tile + 9), wid, fill=(240, 244, 252))
    Path(out_path).parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out_path)
    print(f"Saved concept sheet {out_path} ({len(ids)} items)")


def write_manifest():
    meshes = {}
    for item in CATALOG:
        wid = item["id"]
        meta_path = META_DIR / f"{wid}.json"
        low_path = WEAPONS_DIR / f"{wid}.glb"
        high_path = HIGH_DIR / f"{wid}.glb"
        if not (meta_path.is_file() and low_path.is_file()):
            continue
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        if item.get("blade_base_y") is not None:
            meta["blade_base_m"] = [0.0, item["blade_base_y"], 0.0]
        if item.get("tip_to_max_y") or item.get("bow_tips_to_bounds"):
            raw_glb = low_path.read_bytes()
            jlen = struct.unpack_from("<I", raw_glb, 12)[0]
            g = json.loads(raw_glb[20 : 20 + jlen].decode("utf-8"))
            acc = g["accessors"][g["meshes"][0]["primitives"][0]["attributes"]["POSITION"]]
            min_y, max_y = acc["min"][1], acc["max"][1]
            if item.get("tip_to_max_y") and "tip_offset_m" in meta:
                meta["tip_offset_m"][1] = max_y
            if item.get("bow_tips_to_bounds"):
                if "bowstring_top_m" in meta:
                    meta["bowstring_top_m"][1] = max_y
                if "bowstring_bottom_m" in meta:
                    meta["bowstring_bottom_m"][1] = min_y
        entry = {
            "file": f"{wid}.glb",
            "meta": meta,
        }
        if high_path.is_file():
            entry["high_poly_file"] = f"high/{wid}.glb"
        if item.get("girth"):
            entry["girth"] = item["girth"]
        meshes[wid] = entry

    aliases = {}
    for srd_id, mesh_id, wclass, length_m, cant, sec_grip in SRD_SPECS_ORDER:
        if mesh_id not in meshes:
            continue
        al = {
            "mesh": mesh_id,
            "class": wclass,
            "length_m": length_m,
            "grip_cant_deg": meshes[mesh_id]["meta"].get("grip_cant_deg", 0.0),
        }
        if sec_grip is not None:
            # The alias value replaces the mesh's in play, so a weapon drawn with its own mesh
            # keeps the off-hand grip the bake found on its handle.
            measured = meshes[mesh_id]["meta"].get("secondary_grip_m")
            own_mesh = meshes[mesh_id]["meta"].get("class") == wclass
            al["secondary_grip_m"] = measured if own_mesh and measured is not None else sec_grip
        aliases[srd_id] = al

    MANIFEST.write_text(
        json.dumps({"meshes": meshes, "aliases": aliases}, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    print(f"Wrote {MANIFEST} ({len(meshes)} meshes, {len(aliases)} SRD aliases)")


def resolve_ids(raw_ids):
    if not raw_ids or raw_ids == ["all"]:
        return [item["id"] for item in CATALOG]
    for wid in raw_ids:
        if wid not in CATALOG_BY_ID:
            sys.exit(f"unknown weapon id: {wid}")
    return raw_ids


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list")

    p_con = sub.add_parser("concept")
    p_con.add_argument("--ids", nargs="+", default=["all"])
    p_con.add_argument("--force", action="store_true")
    p_con.add_argument("--workers", type=int, default=6)
    p_con.add_argument("--seed", type=int, default=None)

    p_cs = sub.add_parser("concept-sheet")
    p_cs.add_argument("--ids", nargs="+", default=["all"])
    p_cs.add_argument("--out", required=True)
    p_cs.add_argument("--cols", type=int, default=4)

    p_mesh = sub.add_parser("mesh")
    p_mesh.add_argument("--ids", nargs="+", default=["all"])
    p_mesh.add_argument("--force", action="store_true")
    p_mesh.add_argument("--workers", type=int, default=6)
    p_mesh.add_argument("--max-usd", type=float, default=35.0)

    p_bake = sub.add_parser("bake")
    p_bake.add_argument("--ids", nargs="+", default=["all"])
    p_bake.add_argument("--low-tris", type=int, default=3000)
    p_bake.add_argument("--workers", type=int, default=4)
    p_bake.add_argument("--staging", action="store_true")

    sub.add_parser("manifest")

    args = ap.parse_args()
    if args.cmd == "list":
        for i, item in enumerate(CATALOG, 1):
            c_ok = "C" if (CONCEPTS_DIR / f"{item['id']}.png").is_file() else "."
            r_ok = "R" if (RAW_DIR / f"{item['id']}.glb").is_file() else "."
            h_ok = "H" if (HIGH_DIR / f"{item['id']}.glb").is_file() else "."
            print(f"{i:2d}. [{c_ok}{r_ok}{h_ok}] {item['id']:32s} {item['class']:18s} {item['length_m']:.2f}m")
        return

    if args.cmd == "concept":
        ids = resolve_ids(args.ids)
        bfl_key = read_env_key("BFL_API_KEY")
        items = [CATALOG_BY_ID[i] for i in ids]
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            futs = [ex.submit(generate_one_concept, it, bfl_key, args.force, args.seed) for it in items]
            for f in concurrent.futures.as_completed(futs):
                wid, st, msg = f.result()
                print(f"[concept] {wid:32s} {st:8s} {msg}", flush=True)
        return

    if args.cmd == "concept-sheet":
        build_concept_sheet(resolve_ids(args.ids), args.out, cols=args.cols)
        return

    if args.cmd == "mesh":
        ids = resolve_ids(args.ids)
        todo = [CATALOG_BY_ID[i] for i in ids if args.force or not (RAW_DIR / f"{i}.glb").is_file()]
        est = len(todo) * TRIPO_PRICE_USD
        if est > args.max_usd + 1e-6:
            sys.exit(f"estimated cost ${est:.2f} for {len(todo)} meshes exceeds --max-usd ${args.max_usd:.2f}")
        fal_key = read_env_key("DF_FAL_KEY", "FAL_KEY")
        print(f"Dispatching {len(todo)} Tripo H3.5 jobs (est ${est:.2f}, workers={args.workers})...", flush=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            futs = [ex.submit(generate_one_mesh, it, fal_key, args.force) for it in todo]
            for f in concurrent.futures.as_completed(futs):
                wid, st, msg = f.result()
                print(f"[mesh]    {wid:32s} {st:8s} {msg}", flush=True)
        return

    if args.cmd == "bake":
        if not BAKE_BIN.is_file():
            sys.exit(f"missing release bake binary {BAKE_BIN}; run cargo build --release -p df-rig --example bake_weapon")
        ids = resolve_ids(args.ids)
        items = [CATALOG_BY_ID[i] for i in ids]
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            futs = [ex.submit(bake_one, it, args.low_tris, 2048, 1024, args.staging) for it in items]
            for f in concurrent.futures.as_completed(futs):
                wid, st, msg = f.result()
                print(f"[bake]    {wid:32s} {st:8s} {msg}", flush=True)
        return

    if args.cmd == "manifest":
        write_manifest()


if __name__ == "__main__":
    main()
