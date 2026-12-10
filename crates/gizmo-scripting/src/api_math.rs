//! Vectors and the two number helpers a game script keeps reaching for.
//!
//! `Vec3` is the engine's own vector, registered as a Rhai type: `entity::get_position(id)`
//! returns one, `entity::set_position(id, v)` takes one, and between the two a script adds,
//! scales and normalises without unpacking `x`, `y` and `z` by hand.
//!
//! ```rhai
//! let p = entity::get_position(id);
//! let to_goal = (goal - p).normalize();
//! entity::set_position(id, p + to_goal * speed * dt);
//! ```
//!
//! `Quat` is read-only by design: `entity::get_rotation(id)` returns one so a script can pass it
//! on or look at its four numbers, and builds one with `quat(x, y, z, w)`. Rotations a script
//! composes itself are a separate piece of work, not begun here.

use crate::call::{num, Outcome};
use gizmo_math::{Quat, Vec3};
use rhai::{Dynamic, Engine, FLOAT, INT};

/// Below this length `normalize` answers the zero vector rather than dividing by almost nothing.
const NORMALIZE_EPSILON: f32 = 1e-4;

/// Registers `Vec3`, `Quat`, `vec3`, `quat`, `clamp` and `lerp` in the engine's global namespace.
pub(crate) fn register(engine: &mut Engine) {
    engine.register_type_with_name::<Vec3>("Vec3");
    engine.register_fn(
        "vec3",
        |x: Dynamic, y: Dynamic, z: Dynamic| -> Outcome<Vec3> {
            Ok(Vec3::new(
                num("vec3", &x)?,
                num("vec3", &y)?,
                num("vec3", &z)?,
            ))
        },
    );
    engine.register_get("x", |v: &mut Vec3| FLOAT::from(v.x));
    engine.register_get("y", |v: &mut Vec3| FLOAT::from(v.y));
    engine.register_get("z", |v: &mut Vec3| FLOAT::from(v.z));
    engine.register_fn("set$x", |v: &mut Vec3, x: Dynamic| -> Outcome<()> {
        v.x = num("Vec3.x", &x)?;
        Ok(())
    });
    engine.register_fn("set$y", |v: &mut Vec3, y: Dynamic| -> Outcome<()> {
        v.y = num("Vec3.y", &y)?;
        Ok(())
    });
    engine.register_fn("set$z", |v: &mut Vec3, z: Dynamic| -> Outcome<()> {
        v.z = num("Vec3.z", &z)?;
        Ok(())
    });

    engine.register_fn("+", |a: Vec3, b: Vec3| a + b);
    engine.register_fn("-", |a: Vec3, b: Vec3| a - b);
    engine.register_fn("-", |a: Vec3| -a);
    engine.register_fn("==", |a: Vec3, b: Vec3| a == b);
    engine.register_fn("!=", |a: Vec3, b: Vec3| a != b);
    engine.register_fn("*", |a: Vec3, s: FLOAT| a * s as f32);
    engine.register_fn("*", |a: Vec3, s: INT| a * s as f32);
    engine.register_fn("*", |s: FLOAT, a: Vec3| a * s as f32);
    engine.register_fn("*", |s: INT, a: Vec3| a * s as f32);
    engine.register_fn("/", |a: Vec3, s: FLOAT| a / s as f32);
    engine.register_fn("/", |a: Vec3, s: INT| a / s as f32);

    engine.register_fn("length", |v: &mut Vec3| FLOAT::from(v.length()));
    engine.register_fn("normalize", |v: &mut Vec3| {
        if v.length() > NORMALIZE_EPSILON {
            v.normalize()
        } else {
            Vec3::ZERO
        }
    });
    engine.register_fn("dot", |a: &mut Vec3, b: Vec3| FLOAT::from(a.dot(b)));
    engine.register_fn("cross", |a: &mut Vec3, b: Vec3| a.cross(b));
    engine.register_fn("distance", |a: &mut Vec3, b: Vec3| {
        FLOAT::from(a.distance(b))
    });
    engine.register_fn(
        "lerp",
        |a: &mut Vec3, b: Vec3, t: Dynamic| -> Outcome<Vec3> { Ok(a.lerp(b, num("lerp", &t)?)) },
    );
    // `{:?}` rather than `{}`: Rust writes a whole `f32` without its point (`1`), and a vector that
    // prints as integers reads as if it were one.
    engine.register_fn("to_string", |v: &mut Vec3| {
        format!("({:?}, {:?}, {:?})", v.x, v.y, v.z)
    });
    engine.register_fn("to_debug", |v: &mut Vec3| {
        format!("vec3({:?}, {:?}, {:?})", v.x, v.y, v.z)
    });

    engine.register_type_with_name::<Quat>("Quat");
    engine.register_fn(
        "quat",
        |x: Dynamic, y: Dynamic, z: Dynamic, w: Dynamic| -> Outcome<Quat> {
            Ok(Quat::from_xyzw(
                num("quat", &x)?,
                num("quat", &y)?,
                num("quat", &z)?,
                num("quat", &w)?,
            ))
        },
    );
    engine.register_get("x", |q: &mut Quat| FLOAT::from(q.x));
    engine.register_get("y", |q: &mut Quat| FLOAT::from(q.y));
    engine.register_get("z", |q: &mut Quat| FLOAT::from(q.z));
    engine.register_get("w", |q: &mut Quat| FLOAT::from(q.w));
    engine.register_fn("to_string", |q: &mut Quat| {
        format!("({:?}, {:?}, {:?}, {:?})", q.x, q.y, q.z, q.w)
    });
    engine.register_fn("to_debug", |q: &mut Quat| {
        format!("quat({:?}, {:?}, {:?}, {:?})", q.x, q.y, q.z, q.w)
    });

    // Numbers, integer or decimal: the answer is a decimal.
    engine.register_fn(
        "clamp",
        |v: Dynamic, lo: Dynamic, hi: Dynamic| -> Outcome<FLOAT> {
            let (v, lo, hi) = (
                decimal("clamp", &v)?,
                decimal("clamp", &lo)?,
                decimal("clamp", &hi)?,
            );
            Ok(v.max(lo).min(hi))
        },
    );
    engine.register_fn(
        "lerp",
        |a: Dynamic, b: Dynamic, t: Dynamic| -> Outcome<FLOAT> {
            let (a, b, t) = (
                decimal("lerp", &a)?,
                decimal("lerp", &b)?,
                decimal("lerp", &t)?,
            );
            Ok(a + (b - a) * t)
        },
    );
}

/// A number as a script wrote it, at the script's own precision.
fn decimal(call: &str, value: &Dynamic) -> Outcome<FLOAT> {
    if let Ok(f) = value.as_float() {
        Ok(f)
    } else if let Ok(i) = value.as_int() {
        Ok(i as FLOAT)
    } else {
        Err(format!("{call}: expected a number, got {}", value.type_name()).into())
    }
}

#[cfg(test)]
mod tests {
    use crate::ScriptEngine;

    #[test]
    fn a_script_does_vector_arithmetic() {
        let engine = ScriptEngine::new();
        let eval = |src: &str| {
            engine
                .eval_float(src)
                .unwrap_or_else(|e| panic!("{src}: {e}"))
        };
        assert_eq!(eval("(vec3(1, 2, 3) + vec3(1, 1, 1)).z"), 4.0);
        assert_eq!(eval("(vec3(1, 2, 3) - vec3(1, 1, 1)).x"), 0.0);
        assert_eq!(eval("(vec3(1, 2, 3) * 2).y"), 4.0);
        assert_eq!(eval("(2.5 * vec3(1, 2, 3)).x"), 2.5);
        assert_eq!(eval("(vec3(2, 4, 6) / 2).z"), 3.0);
        assert_eq!(eval("(-vec3(1, 2, 3)).y"), -2.0);
        assert_eq!(eval("vec3(3, 4, 0).length()"), 5.0);
        assert_eq!(eval("vec3(0, 0, 9).normalize().z"), 1.0);
        assert_eq!(eval("vec3(0, 0, 0).normalize().length()"), 0.0);
        assert_eq!(eval("vec3(1, 2, 3).dot(vec3(4, 5, 6))"), 32.0);
        assert_eq!(eval("vec3(1, 0, 0).cross(vec3(0, 1, 0)).z"), 1.0);
        assert_eq!(eval("vec3(0, 0, 0).distance(vec3(0, 3, 4))"), 5.0);
        assert_eq!(eval("vec3(0, 0, 0).lerp(vec3(10, 0, 0), 0.25).x"), 2.5);
        assert_eq!(eval("let v = vec3(1, 2, 3); v.x = 7; v.x"), 7.0);
        assert_eq!(
            eval("if vec3(1, 2, 3) == vec3(1, 2, 3) { 1.0 } else { 0.0 }"),
            1.0
        );
    }

    #[test]
    fn clamp_and_lerp_take_integers_and_decimals() {
        let engine = ScriptEngine::new();
        let eval = |src: &str| {
            engine
                .eval_float(src)
                .unwrap_or_else(|e| panic!("{src}: {e}"))
        };
        assert_eq!(eval("clamp(5, 0, 1)"), 1.0);
        assert_eq!(eval("clamp(-2.5, 0, 1)"), 0.0);
        assert_eq!(eval("clamp(0.5, 0, 1)"), 0.5);
        assert_eq!(eval("lerp(0, 10, 0.5)"), 5.0);
        assert_eq!(eval("lerp(2.0, 4, 1)"), 4.0);
    }

    #[test]
    fn a_quaternion_shows_its_four_numbers() {
        let engine = ScriptEngine::new();
        assert_eq!(engine.eval_float("quat(0, 0, 0, 1).w").unwrap(), 1.0);
        assert_eq!(engine.eval_float("quat(0.5, 0, 0, 1).x").unwrap(), 0.5);
    }
}
