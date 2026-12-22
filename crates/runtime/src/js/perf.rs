//! `phoenix.debug.perf`, the console's handle on [`crate::perf`].

use rquickjs::{
   Array,
   Ctx,
   Function,
   Object,
   function::Opt,
};

use crate::perf;

/// The first `limit` rows, every one when it is missing or not a count.
fn limit(limit: Option<f64>) -> usize {
   limit
      .filter(|limit| limit.is_finite() && *limit >= 0.0)
      .map_or(usize::MAX, |limit| {
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not negative, and the cast saturates past every row there is"
         )]
         let limit = limit as u32;
         usize::try_from(limit).unwrap_or(usize::MAX)
      })
}

/// Adds `debug.perf` to the console's `phoenix`.
pub fn install<'js>(ctx: &Ctx<'js>, phoenix: &Object<'js>) -> rquickjs::Result<()> {
   let api = Object::new(ctx.clone())?;
   api.set("start", Function::new(ctx.clone(), perf::start)?)?;
   api.set("stop", Function::new(ctx.clone(), perf::stop)?)?;
   api.set("reset", Function::new(ctx.clone(), perf::reset)?)?;
   api.set("running", Function::new(ctx.clone(), perf::enabled)?)?;
   api.set(
      "report",
      Function::new(ctx.clone(), |ctx: Ctx<'js>, count: Opt<f64>| {
         let report = perf::report();
         let rows = Array::new(ctx.clone())?;
         for (at, row) in report.rows.iter().take(limit(count.0)).enumerate() {
            let item = Object::new(ctx.clone())?;
            item.set("name", row.name.as_str())?;
            item.set("calls", row.calls)?;
            item.set("totalMs", perf::ms(row.total_ns))?;
            item.set("meanUs", perf::ms(row.mean_ns()) * 1e3)?;
            item.set("maxMs", perf::ms(row.max_ns))?;
            rows.set(at, item)?;
         }
         Ok::<_, rquickjs::Error>(rows)
      })?,
   )?;
   api.set(
      "table",
      Function::new(ctx.clone(), |count: Opt<f64>| {
         perf::table(&perf::report(), limit(count.0.or(Some(20.0))))
      })?,
   )?;
   let debug = Object::new(ctx.clone())?;
   debug.set("perf", api)?;
   phoenix.set("debug", debug)
}
