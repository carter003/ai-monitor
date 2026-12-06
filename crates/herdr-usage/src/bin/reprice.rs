//! Offline maintenance: recalculate NULL costs after manual alias edits.
//!
//! Companion to the price importer; no network access, so alias-only fixes can
//! be applied without refreshing the whole OpenRouter catalogue.

use herdr_usage::{cost, db, db_path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = db_path();
    let mut connection = db::open(&path)?;
    let table = cost::PriceTable::load(&connection)?;
    let repriced = cost::reprice_unpriced_events(&mut connection, &table)?;
    println!("重算历史未计价事件：{repriced} 条（数据库：{}）", path.display());
    Ok(())
}
