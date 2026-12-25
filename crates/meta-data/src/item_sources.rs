// English source of each reviewed translation (CDragon 16.24.8469498).
pub(super) const SOURCES: &[(&str, &str)] = &[
    (
        "item_3057_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown }}<br>After using an Ability, your next Attack deals <physicalDamage>@SpellbladeDamage@ bonus physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br>"#,
    ),
    (
        "item_3078_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown }}<br>After using an Ability, your next Attack deals <physicalDamage>@SpellbladeDamage@ bonus physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br> <br><passive>Quicken</passive><br>Attacking grants <speed>@MoveSpeedBonus@ Move Speed</speed> for @MSDuration@ seconds."#,
    ),
    (
        "item_3100_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown}}<br>After using an Ability, your next Attack within @SpellBladeDuration@ seconds gains <attackSpeed>@SheenASBuff*100@% Attack Speed</attackSpeed> and deals <magicDamage>@SpellbladeDamage@ bonus magic damage</magicDamage> {{ Item_Keyword_OnHit }}."#,
    ),
    (
        "item_3100_tooltipextended",
        r#"{{Item_3100_Tooltip}}<br><br><rules><passive>Spellblade</passive> grants <attackSpeed>@SheenASBuff*100@% Attack Speed</attackSpeed> while readied.</rules>"#,
    ),
    (
        "item_3153_tooltip",
        r#"<passive>Mist's Edge</passive><br>Attacks deal <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }}</physicalDamage> of enemy's current Health as <physicalDamage>bonus physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br><br><passive>Clawing Shadows</passive> {{Item_Cooldown}}<br>Attacking a champion 3 times <status>Slows</status> them by @MoveSpeedMod*-100@% for @MoveSpeedDuration@ second."#,
    ),
    (
        "item_3153_tooltipextended",
        r#"<passive>Mist's Edge</passive><br>Attacks apply an additional <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }} enemy current Health physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br><br><passive>Clawing Shadows</passive> {{Item_Cooldown}}<br>Attacking a champion 3 times <status>Slows</status> them by @MoveSpeedMod*-100@% for @MoveSpeedDuration@ second.<br><br><rules>Maximum <passive>Mist's Edge</passive> damage dealt to minions and jungle monsters is @MonsterDamageCap@.<br>{{ Item_Melee_Ranged_Rules }}</rules>"#,
    ),
    (
        "item_6631_tooltip",
        r#"<passive>Cleave</passive><br>Attacks deal <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }} physical damage</physicalDamage> to nearby enemies."#,
    ),
    (
        "item_6662_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown }}<br>After using an Ability, your next Attack deals <physicalDamage>@SpellbladeDamage@ bonus physical damage</physicalDamage> {{ Item_Keyword_OnHit }} and creates a frost field for @SlowFieldDuration@s that <status>Slows</status> by @SlowAmountMeleeRangedSplit@.<br>"#,
    ),
    (
        "item_223057_tooltip",
        r#"<passive>Spellblade</passive><br>After using an Ability, your next Attack is enhanced with an additional <physicalDamage>@SpellbladeDamage@ physical damage</physicalDamage> {{ Item_Keyword_OnHit }} {{ Item_Cooldown }}.<br>"#,
    ),
    (
        "item_223078_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown }}<br>After using an Ability, your next Attack is enhanced with an additional <physicalDamage>@SpellbladeDamage@ physical damage</physicalDamage>. <br><br><passive>Quicken</passive><br>Attacking a unit grants <speed>@MoveSpeedBonus@ Move Speed</speed> for @MSDuration@ seconds."#,
    ),
    (
        "item_223100_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown}}<br>After using an Ability, your next Attack is enhanced with an additional <magicDamage>@SpellbladeDamage@ magic damage</magicDamage> {{ Item_Keyword_OnHit }}."#,
    ),
    (
        "item_223153_tooltip",
        r#"<passive>Mist's Edge</passive><br>Attacks apply an additional <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }} enemy current Health physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br><br><passive>Clawing Shadows</passive> {{Item_Cooldown}}<br>Attacking a champion 3 times <status>Slows</status> them by {{ Item_Melee_Ranged_Split_Dynamic_B }} for @MoveSpeedDuration@ second."#,
    ),
    (
        "item_223153_tooltipextended",
        r#"<passive>Mist's Edge</passive><br>Attacks apply an additional <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }} enemy current Health physical damage</physicalDamage> {{ Item_Keyword_OnHit }}.<br><br><passive>Clawing Shadows</passive> {{Item_Cooldown}}<br>Attacking a champion 3 times <status>Slows</status> them by {{ Item_Melee_Ranged_Split_Dynamic_B }} for @MoveSpeedDuration@ second."#,
    ),
    (
        "item_226631_tooltip",
        r#"<passive>Cleave</passive><br>Attacks deal <physicalDamage>{{ Item_Melee_Ranged_Split_Dynamic }} physical damage</physicalDamage> to nearby enemies."#,
    ),
    (
        "item_226662_tooltip",
        r#"<passive>Spellblade</passive> {{ Item_Cooldown }}<br>After using an Ability, your next Attack deals <physicalDamage>@SpellbladeDamage@ bonus physical damage</physicalDamage> {{ Item_Keyword_OnHit }} and creates a frost field for @SlowFieldDuration@s that <status>Slows</status> by @SlowAmountMeleeRangedSplit@.<br>"#,
    ),
    (
        "item_773057_tooltip",
        r#"<jadeUnique>Spellblade:</jadeUnique> After using an ability, the next Basic Attack deals bonus <physicalDamage>physical damage</physicalDamage> equal to base <physicalDamage>Attack Damage</physicalDamage> On-Hit (@SpellbladeCooldown@ second cooldown)."#,
    ),
    (
        "item_773078_tooltip",
        r#"<jadeUnique>Rage:</jadeUnique> Basic Attacks grant <speed>@MSBonus@ Move Speed</speed> for @MoveSpeedDuration@ seconds On-Hit. Kills grant <speed>@KillMSBonus@ Move Speed</speed> for @MoveSpeedDuration@ seconds.<br><jadeUnique>Spellblade of Tons of Damage:</jadeUnique> After using an ability, the next Basic Attack deals bonus <physicalDamage>physical damage</physicalDamage> equal to <physicalDamage>200% of base Attack Damage</physicalDamage> On-Hit (@SpellbladeCooldown@ second cooldown)."#,
    ),
    (
        "item_773100_tooltip",
        r#"<jadeUnique>Spellblade of The Arcane:</jadeUnique> After using an ability, the next Basic Attack deals <magicDamage>@SpellbladeDamage@ bonus magic damage</magicDamage> On-Hit (@SpellbladeCooldown@ second cooldown)."#,
    ),
    (
        "item_773153_tooltip",
        r#"<jadeUnique>Ruination:</jadeUnique> Basic Attacks deal <scaleHealth>@AttackHealthPerc*100@% of the target's current Health</scaleHealth> as bonus <physicalDamage>physical damage</physicalDamage> On-Hit. (Max @AttackMaxDamMinions@ to Minions and Monsters)"#,
    ),
];
