# path-of-hypr TODO

Planned features, polish, and bug fixes for future releases.

## 1. Skill Gem Parsing & Trade Filtering
- [ ] Fix `ItemRarity::Gem` parsing in `src/parser.rs` so skill tag lines (`Attack, AoE, Melee...`), `Level: 21`, `Quality: +23%`, `Cost: 39 Mana`, `Attack Damage: 268%`, and gem descriptions are not treated as rollable item affixes.
- [ ] Extract `gem_level`, `gem_sockets` (using `misc_filters.filters.gem_sockets` instead of `equipment_filters.filters.rune_sockets`), `quality`, and `corrupted` cleanly into the top base-properties grid for Skill/Support/Meta Gems.
- [ ] For Gems, match by gem `type` (e.g. `Blood Hunt`) rather than only `category` when searching.

## 2. Pseudo / Combined Stat Filters
- [ ] Add pseudo-stat rows (e.g., `+#% Total Elemental Resistance`, `+# Total Maximum Life`, `+# Total Attributes`) computed from parsed explicit, implicit, and rune affixes.
- [ ] Wire pseudo-stat IDs from `trade2_metadata.json` (`pseudo` group) so rare gear can be price-checked by total stat value instead of exact resistance/attribute types.

## 3. Mixed-Currency Normalization & Price Summary
- [ ] Use the cached `poe.ninja` `divine : exalted : chaos` exchange rates to normalize mixed-currency Trade 2 search results.
- [ ] Display a quick min / median price summary banner in the results pane (e.g., `Median: ~1.4 div (1,240 ex)`).

## 4. Corrupted, Mirrored & Unidentified Filters
- [ ] Surface configurable checkboxes/toggles for `Corrupted`, `Mirrored`, and `Unidentified` in the item header/base properties when applicable.
- [ ] Wire `misc_filters.filters.corrupted`, `misc_filters.filters.mirrored`, `misc_filters.filters.identified`, and `type_filters.filters.rarity` into `build_search_payload` in `src/trade.rs`.

## 5. Clickable Listing Details & Relative Time
- [ ] Format `listing.indexed` into a compact relative timestamp (e.g. `2m ago`, `3h ago`) next to the **Instant** / **In-Person** badge.
- [ ] Support expanding a listing row on click to inspect its rolled modifiers, or clicking an **In-Person** row to copy a whisper message.

## 6. Configurable Default Roll Ranges
- [ ] Add a `config.toml` / Settings option for default affix `min`/`max` pre-fill behavior (e.g. percentage of rolled value like `90%`, `min_only`, or tier span).

## 7. Instant `poe.ninja` Reference Prices for Uncut Gems & Uniques (Optional)
- [ ] Show a one-line `poe.ninja` market average banner at the top of Uncut Gem (`UncutGems` / `LineageSupportGems`) and Unique item overlays on open, without spending a GGG Trade API search slot.
