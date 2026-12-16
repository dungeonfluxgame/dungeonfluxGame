//! Bag, item inspection, and shop screens.

use super::PagesInput;
use super::nav::{item_page, shop_page};
use super::shared::{
    blocks, button, card, count_text, empty, heading, mark, notice, person_named, problem,
    simple_row,
};
use super::tap::PageTap;
use crate::pages::wire::{BagItem, BagLoad, SeatPages};
use crate::phone_kit::PhonePanels;
use crate::phone_kit::nav::page_action;
use crate::phone_kit::page::{Block, PickCard, Row, Stat};
use crate::phone_kit::shell::{ButtonKind, ButtonSpec, PillTone};

/// What the hero carries against their carrying capacity, as a line of numbers.
fn load_stats(load: &BagLoad) -> Block {
    let carried = match &load.capacity {
        Some(capacity) => format!("{} of {capacity}", load.weight),
        None => load.weight.clone(),
    };
    Block::Stats {
        stats: vec![Stat {
            label: "You carry".to_owned(),
            value: carried,
            sub: Some(
                if load.capacity.is_some() {
                    "carrying capacity"
                } else {
                    "no sheet to weigh it by yet"
                }
                .to_owned(),
            ),
            spent: load.over,
        }],
    }
}

/// The load: the total against the capacity, a warning past it, each container against its room,
/// and what has no weight.
fn load_blocks(load: &BagLoad) -> Vec<Block> {
    let mut blocks = vec![load_stats(load)];
    if load.over {
        blocks.push(notice(
            PillTone::Warn,
            "You carry more than your carrying capacity.",
        ));
    }
    if !load.containers.is_empty() {
        blocks.push(heading("Your bags", None));
        blocks.push(Block::Rows {
            rows: load
                .containers
                .iter()
                .map(|container| Row {
                    label: if container.count > 1 {
                        format!("{} ({})", container.name, container.count)
                    } else {
                        container.name.clone()
                    },
                    value: Some(match &container.capacity {
                        Some(capacity) => format!("{} of {capacity}", container.load),
                        None => container.load.clone(),
                    }),
                    because: container.shares.clone(),
                    change: None,
                    mark: container.full.then(|| mark("Full", PillTone::Warn)),
                    picture: None,
                    action: None,
                })
                .collect(),
        });
    }
    if !load.unweighed.is_empty() {
        blocks.push(Block::Paragraph {
            text: format!("Not weighed: {}.", load.unweighed.join(", ")),
        });
    }
    blocks
}

/// A carried thing's line under its name: how many, what they weigh and where they are packed.
fn carried_text(item: &BagItem) -> String {
    [
        Some(count_text(item.count)),
        item.weight.clone(),
        item.stowed.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn parse_weight_lb(text: &str) -> Option<f32> {
    text.split_whitespace()
        .next()
        .and_then(|num| num.parse::<f32>().ok())
}

pub(super) fn bag(input: &PagesInput<'_>) -> PhonePanels {
    let pages = input.pages;
    let mut page = vec![heading("Bag", pages.place.clone())];
    let mut summary_stats = Vec::new();
    if let Some(purse) = &pages.purse {
        summary_stats.push(Stat {
            label: "Purse".to_owned(),
            value: purse.clone(),
            sub: None,
            spent: false,
        });
    }
    if let Some(load) = &pages.load {
        let carried = match &load.capacity {
            Some(capacity) => format!("{} / {capacity}", load.weight),
            None => load.weight.clone(),
        };
        summary_stats.push(Stat {
            label: "Carried".to_owned(),
            value: carried,
            sub: None,
            spent: load.over,
        });
    }
    if !summary_stats.is_empty() {
        page.push(Block::Stats {
            stats: summary_stats,
        });
    }
    if let Some(load) = &pages.load {
        if let (Some(cur), Some(cap)) = (
            parse_weight_lb(&load.weight),
            load.capacity.as_deref().and_then(parse_weight_lb),
        ) && cap > 0.0
        {
            let pct = ((cur / cap) * 100.0).round().clamp(0.0, 100.0) as u8;
            page.push(Block::Meter {
                label: format!("Carrying capacity ({pct}%)"),
                percent: pct,
                tone: if load.over {
                    PillTone::Warn
                } else {
                    PillTone::Good
                },
            });
        }
        if load.over {
            page.push(notice(
                PillTone::Warn,
                "You carry more than your carrying capacity.",
            ));
        }
        if !load.containers.is_empty() {
            page.extend(load_blocks(load).into_iter().skip(1));
        }
    }
    let rows: Vec<Row> = pages
        .items
        .iter()
        .map(|item| Row {
            label: item.name.clone(),
            value: None,
            because: Some(carried_text(item)),
            change: Some(String::new()),
            mark: None,
            picture: item.picture.clone(),
            action: Some(page_action(&item_page(&item.id))),
        })
        .collect();
    let carries_nothing = rows.is_empty();
    if !carries_nothing {
        if pages
            .load
            .as_ref()
            .is_some_and(|load| !load.containers.is_empty())
        {
            page.push(heading("Carried items", None));
        }
        page.push(Block::Rows { rows });
    }
    if !pages.keepers.is_empty() {
        page.push(heading(
            "Trade here",
            Some("Talk with a keeper to buy, sell, or haggle.".to_owned()),
        ));
        page.push(Block::Rows {
            rows: pages
                .keepers
                .iter()
                .map(|keeper| Row {
                    label: keeper.name.clone(),
                    value: None,
                    because: keeper.about.clone(),
                    change: Some("Trade".to_owned()),
                    mark: None,
                    picture: keeper.portrait.clone(),
                    action: Some(PageTap::Trade(keeper.id.clone()).action()),
                })
                .collect(),
        });
    }
    if !pages.wares.is_empty() {
        page.push(Block::Rows {
            rows: pages
                .wares
                .iter()
                .map(|ware| simple_row(ware.name.clone(), Some(ware.price.clone())))
                .collect(),
        });
    }
    let mut panels = blocks(page);
    if carries_nothing {
        panels.empty = Some(empty(
            "Your bag is empty",
            "What you buy, find or make shows up here.",
        ));
    }
    panels
}

pub(super) fn item(input: &PagesInput<'_>, id: &str) -> PhonePanels {
    let Some(item) = input.pages.items.iter().find(|item| item.id == id) else {
        let mut panels = blocks(Vec::new());
        panels.empty = Some(empty("Not in your bag", "You no longer carry this."));
        return panels;
    };
    let mut page = match &item.picture {
        Some(picture) => vec![Block::Inspect {
            picture: picture.clone(),
            title: item.name.clone(),
            rarity: None,
            text: item.look.clone(),
        }],
        None => vec![
            heading(&item.name, None),
            Block::Paragraph {
                text: item.look.clone(),
            },
        ],
    };
    let mut rows = vec![Row {
        label: "You carry".to_owned(),
        value: Some(count_text(item.count)),
        because: Some(
            if item.kept {
                "Using it does not use it up."
            } else {
                "Using it uses it up."
            }
            .to_owned(),
        ),
        change: None,
        mark: None,
        picture: None,
        action: None,
    }];
    for (label, value) in [("Weight", &item.weight), ("Packed", &item.stowed)] {
        if let Some(value) = value {
            rows.push(simple_row(label, Some(value.clone())));
        }
    }
    page.push(Block::Rows { rows });
    if let Some(worth) = &item.worth {
        page.push(notice(PillTone::Neutral, &format!("Worth {worth}")));
    }
    page.push(Block::Buttons {
        buttons: bag_buttons(input, &item.id),
    });
    page.extend(problem(input));
    blocks(page)
}

/// What the hands can do with an item: use it, drop it, and give or sell it to the one the player
/// speaks to (on Talk), when they speak to someone.
fn bag_buttons(input: &PagesInput<'_>, item: &str) -> Vec<ButtonSpec> {
    let mut buttons = vec![
        button(
            "Use",
            ButtonKind::Primary,
            PageTap::Use(item.to_owned()).action(),
        ),
        button(
            "Drop",
            ButtonKind::Secondary,
            PageTap::Drop(item.to_owned()).action(),
        ),
    ];
    let addressed = input
        .ui
        .addressing
        .as_deref()
        .and_then(|id| person_named(input, id));
    match addressed {
        Some(person) => {
            buttons.push(button(
                &format!("Give to {}", person.name),
                ButtonKind::Secondary,
                PageTap::Give(item.to_owned()).action(),
            ));
            buttons.push(button(
                &format!("Sell to {}", person.name),
                ButtonKind::Secondary,
                PageTap::Sell(item.to_owned()).action(),
            ));
        }
        None => buttons.push(ButtonSpec {
            label: "Give or sell".to_owned(),
            kind: ButtonKind::Secondary,
            enabled: false,
            reason: Some("Pick who you speak to on Talk to give or sell it.".to_owned()),
            action: None,
        }),
    }
    buttons
}

/// The shops here as cards, each opening its page.
pub fn shop_cards(pages: &SeatPages) -> Vec<PickCard> {
    pages
        .shops
        .iter()
        .filter(|shop| !shop.lines.is_empty())
        .map(|shop| PickCard {
            action: Some(page_action(&shop_page(&shop.id))),
            ..card(
                &format!("Shop with {}", shop.keeper),
                Some(match shop.lines.len() {
                    1 => "1 ware".to_owned(),
                    count => format!("{count} wares"),
                }),
                None,
            )
        })
        .collect()
}

/// A shop's page: its wares with price, weight and stock, Buy on each the shop sells by a tap,
/// and the hero's purse and load to buy against. A ware off the catalog is haggled for on Talk.
pub(super) fn shop(input: &PagesInput<'_>, id: &str) -> PhonePanels {
    let pages = input.pages;
    let Some(shop) = pages.shops.iter().find(|shop| shop.id == id) else {
        let mut panels = blocks(Vec::new());
        panels.empty = Some(empty("No shop here", "This shop is not where you are now."));
        return panels;
    };
    let mut page = vec![heading(
        &format!("{}'s wares", shop.keeper),
        Some("Tap Buy, or talk with the keeper to haggle.".to_owned()),
    )];
    if let Some(purse) = &pages.purse {
        page.push(notice(PillTone::Neutral, &format!("Your purse: {purse}")));
    }
    if let Some(load) = &pages.load {
        page.push(load_stats(load));
    }
    page.extend(problem(input));
    let rows = shop
        .lines
        .iter()
        .map(|line| {
            let mut about = Vec::new();
            if let Some(weight) = &line.weight {
                about.push(format!("{weight} each"));
            }
            if line.per > 1 {
                about.push(format!("sold {} at a time", line.per));
            }
            about.push(if line.in_stock == 0 {
                "sold out".to_owned()
            } else {
                format!("{} in stock", line.in_stock)
            });
            let (change, action) = if !line.buyable {
                about.push("haggle with the keeper".to_owned());
                ("Haggle", Some(PageTap::Trade(shop.id.clone()).action()))
            } else if line.in_stock >= u64::from(line.per) {
                let buy = PageTap::Buy {
                    shop: shop.id.clone(),
                    item: line.item.clone(),
                    qty: line.per,
                };
                ("Buy", Some(buy.action()))
            } else {
                ("Buy", None)
            };
            Row {
                label: line.name.clone(),
                value: Some(line.price.clone()),
                because: Some(about.join(" · ")),
                change: action.as_ref().map(|_| change.to_owned()),
                mark: None,
                picture: None,
                action,
            }
        })
        .collect::<Vec<_>>();
    let nothing = rows.is_empty();
    if !nothing {
        page.push(Block::Rows { rows });
    }
    let mut panels = blocks(page);
    if nothing {
        panels.empty = Some(empty(
            "Nothing for sale",
            "The shop has nothing left to sell.",
        ));
    }
    panels
}
