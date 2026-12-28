//! How a sprite's image fills its quad (`SpriteFill`), and its flash, on a GPU: each against the same
//! picture put together from ordinary sprites.

use super::instance_set_render_tests::{compare, picture, renderer};
use crate::bundles::{CameraBundle, PointLightBundle};
use crate::core::World;
use crate::math::{Vec2, Vec3, Vec4};
use crate::physics::components::{GlobalTransform, Transform};
use crate::renderer::components::Sprite;
use crate::renderer::sprite::{SpriteAmbient, SpriteFilter, SpriteImageId};
use crate::renderer::Renderer;

/// A 16 × 8 sheet: on the left a cell with every texel its own colour, on the right pure magenta, which
/// no picture here should hold.
fn sheet() -> Vec<u8> {
    let texel = |x: u32, y: u32| {
        if x < 8 {
            let (r, g) = ((x * 30) as u8, (y * 30) as u8);
            [r, g, 40, 255]
        } else {
            [255, 0, 255, 255]
        }
    };
    (0..8)
        .flat_map(|y| (0..16).flat_map(move |x| texel(x, y)))
        .collect()
}

const CELL: [f32; 4] = [0.0, 0.0, 0.5, 1.0];

fn camera() -> CameraBundle {
    CameraBundle {
        position: Vec3::ZERO,
        yaw: -std::f32::consts::FRAC_PI_2,
        primary: true,
        ..Default::default()
    }
}

/// Screen sprites on an empty scene.
fn drawn(renderer: &mut Renderer, sprites: Vec<Sprite>) -> Vec<u8> {
    let mut world = World::new();
    for sprite in sprites {
        world.spawn_bundle((sprite,));
    }
    world.spawn_bundle(camera());
    super::ensure_global_transforms(&mut world);
    picture(renderer, &mut world)
}

fn load(renderer: &mut Renderer, filter: SpriteFilter) -> SpriteImageId {
    renderer
        .load_sprite_rgba(&sheet(), 16, 8, filter)
        .expect("a sheet")
}

fn magenta(picture: &[u8]) -> usize {
    let pixels = picture.chunks(4);
    pixels
        .filter(|p| p[0] > 120 && p[1] < 20 && p[2] > 120)
        .count()
}

/// One tiled sprite is the picture of a sprite for each repeat, moved, mirrored or neither — and the
/// sheet's next cell shows in neither.
#[test]
fn a_tiled_sprite_is_its_repeats() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let image = load(&mut renderer, SpriteFilter::Nearest);
    // Four pixels a texel: a repeat every 32.
    let cell = |x: i32, y: i32, flip: bool| {
        let at = Vec2::new(x as f32 * 32.0, y as f32 * 32.0);
        Sprite::screen(image, Vec2::splat(32.0), at)
            .with_uv_rect(CELL)
            .with_flip(flip, false)
    };
    for flip in [false, true] {
        let cells = (0..16).map(|i| cell(i % 4, i / 4, flip)).collect();
        let apart = drawn(&mut renderer, cells);
        let one = Sprite::screen(image, Vec2::splat(128.0), Vec2::ZERO)
            .with_uv_rect(CELL)
            .with_flip(flip, false)
            .tiled(Vec2::splat(32.0), Vec2::ZERO);
        let one = drawn(&mut renderer, vec![one]);
        assert!(
            one.chunks(4).any(|p| p[0] > 150),
            "nothing was drawn (flip {flip})"
        );
        assert_eq!(compare(&apart, &one).1, 0, "flip {flip}");
    }
    // Moved 12 right and 20 down, a whole number of repeats further on is the same place.
    let cells = (0..25)
        .map(|i| {
            let at = Vec2::new((i % 5) as f32 * 32.0 - 20.0, (i / 5) as f32 * 32.0 - 12.0);
            Sprite::screen(image, Vec2::splat(32.0), at).with_uv_rect(CELL)
        })
        .collect();
    let apart = drawn(&mut renderer, cells);
    let one = Sprite::screen(image, Vec2::splat(128.0), Vec2::ZERO)
        .with_uv_rect(CELL)
        .tiled(Vec2::splat(32.0), Vec2::new(12.0 + 3200.0, 20.0 - 320.0));
    assert_eq!(compare(&apart, &drawn(&mut renderer, vec![one])).1, 0);
}

/// A smoothly filtered part repeats as a picture of the repeats would be filtered: without a line at
/// the seams, and without the sheet's next cell in them — drawn larger and smaller.
#[test]
fn a_smooth_tiled_sprite_has_no_seams() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let image = load(&mut renderer, SpriteFilter::Linear);
    // The cell four times by four in an image of its own: what a repeating sampler would show.
    let source = sheet();
    let wide: Vec<u8> = (0..32usize)
        .flat_map(|y| (0..32usize).map(move |x| ((y % 8) * 16 + x % 8) * 4))
        .flat_map(|i| source[i..i + 4].to_vec())
        .collect();
    let wide = renderer
        .load_sprite_rgba(&wide, 32, 32, SpriteFilter::Linear)
        .expect("the repeats");
    for repeat in [32.0, 27.0, 5.0] {
        let size = Vec2::splat(repeat * 4.0);
        let one = Sprite::screen(image, size, Vec2::ZERO)
            .with_uv_rect(CELL)
            .tiled(Vec2::splat(repeat), Vec2::ZERO);
        let one = drawn(&mut renderer, vec![one]);
        let whole = drawn(&mut renderer, vec![Sprite::screen(wide, size, Vec2::ZERO)]);
        assert_eq!(
            magenta(&one),
            0,
            "a repeat of {repeat} px shows its neighbour"
        );
        // The outside edge of the big image clamps where the pattern wraps: compared inside it.
        let edge = (repeat * 4.0) as usize - repeat as usize / 4 - 1;
        let first = repeat as usize / 4 + 1;
        let worst = (0..one.len() / 4)
            .filter(|i| {
                let (x, y) = (i % 128, i / 128);
                (first..edge).contains(&x) && (first..edge).contains(&y)
            })
            .flat_map(|i| (0..3).map(move |c| i * 4 + c))
            .map(|i| one[i].abs_diff(whole[i]))
            .max();
        println!("a repeat of {repeat} px: worst {worst:?}");
        let most = if repeat < 8.0 { 24 } else { 3 };
        assert!(worst <= Some(most), "a repeat of {repeat} px: {worst:?}");
    }
}

/// A sliced sprite is the nine sprites it stands for.
#[test]
fn a_sliced_sprite_is_its_nine_pieces() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let image = load(&mut renderer, SpriteFilter::Nearest);
    let (at, size) = (Vec2::new(8.0, 12.0), Vec2::new(112.0, 96.0));
    let one = Sprite::screen(image, size, at)
        .with_uv_rect(CELL)
        .sliced([2.0, 1.0, 3.0, 2.0], 4.0);
    let one = drawn(&mut renderer, vec![one]);
    let (xs, us) = ([0.0, 8.0, 100.0, 112.0], [0.0, 2.0, 5.0, 8.0]);
    let (ys, vs) = ([0.0, 4.0, 88.0, 96.0], [0.0, 1.0, 6.0, 8.0]);
    let pieces = (0..9)
        .map(|n| {
            let (i, j) = (n % 3, n / 3);
            let corner = Vec2::new(xs[i], ys[j]);
            let size = Vec2::new(xs[i + 1], ys[j + 1]) - corner;
            Sprite::screen(image, size, at + corner).with_uv_rect([
                us[i] / 16.0,
                vs[j] / 8.0,
                us[i + 1] / 16.0,
                vs[j + 1] / 8.0,
            ])
        })
        .collect();
    let apart = drawn(&mut renderer, pieces);
    assert!(one.chunks(4).any(|p| p[0] > 150), "nothing was drawn");
    let (worst, differing) = compare(&one, &apart);
    assert_eq!(differing, 0, "worst {worst}");
}

/// In the world, a lit sprite tiled or sliced is lit as the same picture in plain sprites is.
#[test]
fn a_lit_world_sprite_is_filled_the_same() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let image = load(&mut renderer, SpriteFilter::Nearest);
    // Two units across about the origin; a piece at `from`, by its anchor.
    let part = |from: Vec2, size: Vec2| {
        let mut s = Sprite::world(image, size).with_uv_rect(CELL).lit();
        s.anchor = -from / size;
        s
    };
    let mut place = |sprites: Vec<Sprite>| {
        let mut world = World::new();
        world.insert_resource(SpriteAmbient(Vec3::splat(0.1)));
        for s in sprites {
            world.spawn_bundle((
                Transform::new(Vec3::new(-1.0, 1.0, -4.0)),
                GlobalTransform::default(),
                s,
            ));
        }
        world.spawn_bundle(PointLightBundle {
            position: Vec3::new(0.5, 0.5, -3.0),
            intensity: 6.0,
            ..Default::default()
        });
        world.spawn_bundle(camera());
        super::ensure_global_transforms(&mut world);
        picture(&mut renderer, &mut world)
    };
    let whole = part(Vec2::ZERO, Vec2::splat(2.0));
    let blank = place(vec![]);
    let tiled = place(vec![whole.clone().tiled(Vec2::splat(1.0), Vec2::ZERO)]);
    let four = (0..4).map(|i| part(Vec2::new((i % 2) as f32, (i / 2) as f32), Vec2::ONE));
    let four = place(four.collect());
    assert!(compare(&blank, &tiled).1 > 500, "nothing was drawn");
    // A texel's edge can fall on either side of a pixel's centre.
    let (worst, differing) = compare(&tiled, &four);
    println!("tiled: worst {worst}, {differing} pixels");
    assert!(differing < 60, "tiled: worst {worst}, {differing} pixels");
    // A frame drawn at the size it has is the plain sprite.
    let sliced = place(vec![whole.clone().sliced([2.0; 4], 0.25)]);
    let (worst, differing) = compare(&sliced, &place(vec![whole]));
    println!("sliced: worst {worst}, {differing} pixels");
    assert!(differing < 60, "sliced: worst {worst}, {differing} pixels");
}

/// A flash covers the image in its colour, by as much as asked, and leaves its transparent part alone.
#[test]
fn a_flash_paints_the_image_and_not_its_box() {
    let _gpu = crate::test_gpu::gpu_lock();
    let Some(mut renderer) = renderer() else {
        return;
    };
    // The left half nearly black, the right half transparent.
    let texels: Vec<u8> = [[10, 10, 10, 255], [255, 255, 255, 0]].concat();
    let image = renderer
        .load_sprite_rgba(&texels, 2, 1, SpriteFilter::Nearest)
        .expect("two texels");
    let mut with = |flash: Vec4| {
        let s = Sprite::screen(image, Vec2::splat(128.0), Vec2::ZERO).with_flash(flash);
        let p = drawn(&mut renderer, vec![s]);
        let at = |x: usize| {
            let i = (64 * 128 + x) * 4;
            [p[i], p[i + 1], p[i + 2]]
        };
        (at(32), at(96))
    };
    let (dark, behind) = with(Vec4::ZERO);
    assert!(dark.iter().all(|c| *c < 16), "{dark:?}");
    let (white, still) = with(Vec4::ONE);
    assert!(white.iter().all(|c| *c > 250), "{white:?}");
    assert_eq!(behind, still);
    let (half, _) = with(Vec4::new(1.0, 0.0, 0.0, 0.5));
    assert!(half[0] > 100 && half[0] < 250 && half[1] < 16, "{half:?}");
}
