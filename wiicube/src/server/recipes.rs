//! Crafting: which recipe a grid makes (ShapedRecipe and ShapelessRecipe.matches), from
//! `world/recipes.txt` (see `wiicube-prepare/src/world.rs`). The special recipes (dyeing, banners,
//! fireworks, repairing, ...) and those whose result has components aren't there. And what the
//! furnaces cook (AbstractCookingRecipe).

use std::collections::HashMap;
use std::path::Path;

/// An ingredient: the items that do, by id, in order.
type Ingredient = Vec<i32>;

enum Shape {
    Shaped { width: usize, height: usize, cells: Vec<Option<Ingredient>> },
    Shapeless(Vec<Ingredient>),
}

struct Recipe {
    shape: Shape,
    result: i32,
    count: i32,
}

/// A furnace's recipe: for a furnace (0), a blast furnace (1) or a smoker (2).
pub struct Cooking {
    pub furnace: usize,
    pub ingredient: Ingredient,
    pub result: i32,
    pub count: i32,
    /// Ticks it takes, at the usual speed.
    pub ticks: i32,
}

pub struct Recipes(Vec<Recipe>, Vec<Cooking>);

impl Recipes {
    pub fn load(path: &Path, ids: &HashMap<String, i32>) -> Recipes {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let ingredient = |s: &str| -> Option<Ingredient> {
            let list: Ingredient = s.split(',').filter_map(|n| ids.get(n).copied()).collect();
            (!list.is_empty()).then_some(list)
        };
        let mut out = Vec::new();
        let mut cooking = Vec::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let recipe = match f.as_slice() {
                ["cook", kind, result, count, ticks, _experience, item] => {
                    let furnace = match *kind {
                        "smelting" => 0,
                        "blasting" => 1,
                        "smoking" => 2,
                        _ => continue,
                    };
                    if let (Some(ingredient), Some(&result), Ok(count), Ok(ticks)) = (ingredient(item), ids.get(*result), count.parse(), ticks.parse()) {
                        cooking.push(Cooking { furnace, ingredient, result, count, ticks });
                    }
                    continue;
                }
                ["shaped", w, h, result, count, cells @ ..] => {
                    let (Ok(width), Ok(height)) = (w.parse::<usize>(), h.parse::<usize>()) else { continue };
                    if cells.len() != width * height {
                        continue;
                    }
                    let cells: Vec<Option<Ingredient>> = cells.iter().map(|c| if *c == "-" { None } else { ingredient(c) }).collect();
                    // An item that isn't known makes the recipe one that never matches: left out.
                    if cells.iter().zip(f[5..].iter()).any(|(c, s)| c.is_none() && *s != "-") {
                        continue;
                    }
                    (Shape::Shaped { width, height, cells }, result, count)
                }
                ["shapeless", result, count, parts @ ..] => {
                    let Some(parts) = parts.iter().map(|p| ingredient(p)).collect::<Option<Vec<_>>>() else { continue };
                    (Shape::Shapeless(parts), result, count)
                }
                _ => continue,
            };
            let (shape, result, count) = recipe;
            let (Some(&result), Ok(count)) = (ids.get(*result), count.parse()) else { continue };
            out.push(Recipe { shape, result, count });
        }
        Recipes(out, cooking)
    }

    /// RecipeManager.getRecipeFor for a furnace: what cooks an item.
    pub fn cooked(&self, furnace: usize, item: i32) -> Option<&Cooking> {
        self.1.iter().find(|c| c.furnace == furnace && c.ingredient.contains(&item))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// What a grid (`size` wide and high, the items by id, row by row) makes, and how many.
    pub fn result(&self, grid: &[Option<i32>], size: usize) -> Option<(i32, i32)> {
        // CraftingInput: the grid shrunk to what has items.
        let used = |x: usize, y: usize| grid.get(y * size + x).is_some_and(Option::is_some);
        let xs: Vec<usize> = (0..size).filter(|&x| (0..size).any(|y| used(x, y))).collect();
        let ys: Vec<usize> = (0..size).filter(|&y| (0..size).any(|x| used(x, y))).collect();
        let (&left, &right, &top, &bottom) = (xs.first()?, xs.last()?, ys.first()?, ys.last()?);
        let (w, h) = (right - left + 1, bottom - top + 1);
        let at = |x: usize, y: usize| grid[(top + y) * size + left + x];
        let items: Vec<i32> = grid.iter().flatten().copied().collect();
        self.0
            .iter()
            .find(|r| match &r.shape {
                Shape::Shaped { width, height, cells } => {
                    *width == w
                        && *height == h
                        && [false, true].into_iter().any(|mirrored| {
                            (0..h).all(|y| {
                                (0..w).all(|x| {
                                    let cell = &cells[y * w + if mirrored { w - 1 - x } else { x }];
                                    match (cell, at(x, y)) {
                                        (None, None) => true,
                                        (Some(i), Some(item)) => i.contains(&item),
                                        _ => false,
                                    }
                                })
                            })
                        })
                }
                Shape::Shapeless(parts) => parts.len() == items.len() && assign(parts, &items, &mut vec![false; items.len()]),
            })
            .map(|r| (r.result, r.count))
    }
}

/// Whether each ingredient can have an item of its own.
fn assign(parts: &[Ingredient], items: &[i32], taken: &mut [bool]) -> bool {
    let Some((first, rest)) = parts.split_first() else { return true };
    for i in 0..items.len() {
        if !taken[i] && first.contains(&items[i]) {
            taken[i] = true;
            if assign(rest, items, taken) {
                return true;
            }
            taken[i] = false;
        }
    }
    false
}

/// Item.getCraftingRemainder: what stays in the grid of an item used.
pub fn remainder(name: &str) -> Option<&'static str> {
    match name {
        "minecraft:milk_bucket" | "minecraft:water_bucket" | "minecraft:lava_bucket" | "minecraft:powder_snow_bucket" => Some("minecraft:bucket"),
        "minecraft:honey_bottle" | "minecraft:dragon_breath" => Some("minecraft:glass_bottle"),
        _ => None,
    }
}
