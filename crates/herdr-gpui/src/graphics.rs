//! Images programs draw in a terminal (Kitty graphics): the bytes the
//! server sends once per image, kept while placements use them, and where
//! each placement lands over the cells.

use std::collections::HashMap;
use std::sync::Arc;

use herdr::protocol::{
    SurfaceGraphicsAsset, SurfaceGraphicsAssetKey, SurfaceGraphicsFormat, SurfaceGraphicsPlacement,
    SurfaceGraphicsScene,
};

/// An image's pixels as GPUI draws them: BGRA, one frame.
pub fn decode(asset: &SurfaceGraphicsAsset) -> Option<gpui::RenderImage> {
    let key = &asset.key;
    let rgba = match key.format {
        SurfaceGraphicsFormat::Png => image::load_from_memory(&asset.data).ok()?.to_rgba8(),
        SurfaceGraphicsFormat::Rgba => {
            image::RgbaImage::from_raw(key.image_width, key.image_height, asset.data.clone())?
        }
        SurfaceGraphicsFormat::Rgb => {
            let rgb =
                image::RgbImage::from_raw(key.image_width, key.image_height, asset.data.clone())?;
            image::DynamicImage::ImageRgb8(rgb).to_rgba8()
        }
    };
    let mut bgra = rgba;
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(gpui::RenderImage::new(vec![image::Frame::new(bgra)]))
}

/// The images placements may use, by the key the server names them with.
#[derive(Default)]
pub struct GraphicsCache {
    images: HashMap<SurfaceGraphicsAssetKey, Arc<gpui::RenderImage>>,
}

impl GraphicsCache {
    /// Takes a scene: decodes its new images, and drops the ones neither a
    /// placement nor the server's retained list still names.
    pub fn absorb(&mut self, scene: &SurfaceGraphicsScene) {
        for asset in &scene.assets {
            if !self.images.contains_key(&asset.key) {
                if let Some(image) = decode(asset) {
                    self.images.insert(asset.key.clone(), Arc::new(image));
                }
            }
        }
        self.images.retain(|key, _| {
            scene
                .placements
                .iter()
                .any(|placement| &placement.asset == key)
                || scene.retained_assets.contains(key)
        });
    }

    pub fn get(&self, key: &SurfaceGraphicsAssetKey) -> Option<Arc<gpui::RenderImage>> {
        self.images.get(key).cloned()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

/// Where a placement draws, in pixels from the terminal's origin: the
/// cells it covers, and the whole image's rectangle placed so that its
/// source crop fills those cells. Returns `(cells, image)` as
/// `(x, y, width, height)`.
pub fn placement_rects(
    placement: &SurfaceGraphicsPlacement,
    image_size: (u32, u32),
    cell: (f32, f32),
) -> Option<([f32; 4], [f32; 4])> {
    let (cell_w, cell_h) = cell;
    let width = placement.cols as f32 * cell_w;
    let height = placement.rows as f32 * cell_h;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x = f32::from(placement.x) * cell_w + placement.x_offset as f32;
    let y = f32::from(placement.y) * cell_h + placement.y_offset as f32;
    let source_w = if placement.source_width == 0 {
        image_size.0
    } else {
        placement.source_width
    };
    let source_h = if placement.source_height == 0 {
        image_size.1
    } else {
        placement.source_height
    };
    if source_w == 0 || source_h == 0 {
        return None;
    }
    let scale_x = width / source_w as f32;
    let scale_y = height / source_h as f32;
    let image = [
        x - placement.source_x as f32 * scale_x,
        y - placement.source_y as f32 * scale_y,
        image_size.0 as f32 * scale_x,
        image_size.1 as f32 * scale_y,
    ];
    Some(([x, y, width, height], image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::SurfaceGraphicsSource;

    fn key(
        format: SurfaceGraphicsFormat,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> SurfaceGraphicsAssetKey {
        SurfaceGraphicsAssetKey {
            source: SurfaceGraphicsSource::PaneLayer {
                pane_id: "p".into(),
                layer_id: format!("{format:?}{width}"),
            },
            image_width: width,
            image_height: height,
            format,
            data_len: data.len() as u64,
            data_fingerprint: 0,
        }
    }

    fn asset(
        format: SurfaceGraphicsFormat,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> SurfaceGraphicsAsset {
        SurfaceGraphicsAsset {
            key: key(format, width, height, data),
            data: data.to_vec(),
        }
    }

    #[test]
    fn raw_pixels_are_turned_to_bgra_and_short_data_is_refused() {
        let rgba = decode(&asset(SurfaceGraphicsFormat::Rgba, 1, 1, &[10, 20, 30, 40])).unwrap();
        assert_eq!(rgba.as_bytes(0).unwrap(), [30, 20, 10, 40]);
        let rgb = decode(&asset(SurfaceGraphicsFormat::Rgb, 1, 1, &[10, 20, 30])).unwrap();
        assert_eq!(rgb.as_bytes(0).unwrap(), [30, 20, 10, 255]);
        assert!(decode(&asset(SurfaceGraphicsFormat::Rgba, 2, 2, &[1, 2, 3])).is_none());
        assert!(decode(&asset(SurfaceGraphicsFormat::Png, 1, 1, b"not png")).is_none());
    }

    fn placement(asset: &SurfaceGraphicsAssetKey) -> SurfaceGraphicsPlacement {
        SurfaceGraphicsPlacement {
            asset: asset.clone(),
            logical_placement_id: 1,
            x: 2,
            y: 3,
            cols: 4,
            rows: 2,
            source_x: 0,
            source_y: 0,
            source_width: 0,
            source_height: 0,
            x_offset: 0,
            y_offset: 0,
            z: 0,
            scrollback_offset: 0,
        }
    }

    #[test]
    fn images_stay_while_placed_or_retained() {
        let one = asset(SurfaceGraphicsFormat::Rgba, 1, 1, &[1, 2, 3, 4]);
        let two = asset(SurfaceGraphicsFormat::Rgb, 1, 1, &[1, 2, 3]);
        let mut cache = GraphicsCache::default();
        cache.absorb(&SurfaceGraphicsScene {
            assets: vec![one.clone(), two.clone()],
            placements: vec![placement(&one.key)],
            retained_assets: vec![two.key.clone()],
        });
        assert_eq!(cache.len(), 2);
        cache.absorb(&SurfaceGraphicsScene {
            assets: Vec::new(),
            placements: vec![placement(&one.key)],
            retained_assets: Vec::new(),
        });
        assert_eq!(cache.len(), 1, "an image sent once stays while placed");
        assert!(cache.get(&one.key).is_some());
        cache.absorb(&SurfaceGraphicsScene::default());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn a_placement_fills_its_cells_and_a_crop_shifts_the_whole_image() {
        let key = key(SurfaceGraphicsFormat::Rgba, 100, 50, &[]);
        let mut whole = placement(&key);
        let (cells, image) = placement_rects(&whole, (100, 50), (10.0, 20.0)).unwrap();
        assert_eq!(cells, [20.0, 60.0, 40.0, 40.0]);
        assert_eq!(image, cells, "the whole image fills the cells");
        whole.source_x = 50;
        whole.source_width = 50;
        whole.source_height = 50;
        let (cells, image) = placement_rects(&whole, (100, 50), (10.0, 20.0)).unwrap();
        assert_eq!(cells, [20.0, 60.0, 40.0, 40.0]);
        assert_eq!(
            image,
            [-20.0, 60.0, 80.0, 40.0],
            "the right half lands on the cells"
        );
        whole.cols = 0;
        assert!(placement_rects(&whole, (100, 50), (10.0, 20.0)).is_none());
    }
}
