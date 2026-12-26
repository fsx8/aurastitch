#[cfg(test)]
mod tests {
    use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig};
    use image::{DynamicImage, RgbaImage};

    // Simple pseudo-random number generator
    struct PngRng {
        state: u64,
    }

    impl PngRng {
        fn new(seed: u64) -> Self {
            Self { state: seed }
        }

        fn next(&mut self) -> u8 {
            self.state = self.state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (self.state >> 33) as u8
        }
    }

    fn create_test_pattern(w: u32, h: u32, seed_offset: u64) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        let mut rng = PngRng::new(12345 + seed_offset);

        for y in 0..h {
            for x in 0..w {
                let val = rng.next();
                img.put_pixel(x, y, image::Rgba([val, val, val, 255]));
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn test_pipeline_aligns_identical_images() {
        // Two identical images should align perfectly with identity transform
        let img1 = create_test_pattern(256, 256, 0);
        let img2 = create_test_pattern(256, 256, 0);

        let config = AlignmentPipelineConfig::fast();
        let pipeline = AlignmentPipeline::new(config);

        let result = pipeline
            .align_images(&[img1, img2], None)
            .expect("Pipeline crashed");

        println!("Report summary: {:?}", result.report.summary);

        // With the bug (random seed per image), this should fail to find matches
        assert!(
            result.success,
            "Alignment should succeed for identical images"
        );
        assert!(
            result.report.summary.num_pairs_matched >= 1,
            "Should match the pair"
        );
    }

    #[test]
    fn test_pipeline_aligns_overlapping_images() {
        // Create a large image and crop two overlapping views
        let large_w = 400;
        let large_h = 256;
        let large_img = create_test_pattern(large_w, large_h, 0);

        // View 1: 0..256
        let view1 = large_img.crop_imm(0, 0, 256, 256);
        // View 2: 32..288 (32px shift)
        let view2 = large_img.crop_imm(32, 0, 256, 256);

        let config = AlignmentPipelineConfig::fast();
        let pipeline = AlignmentPipeline::new(config);

        let result = pipeline
            .align_images(&[view1, view2], None)
            .expect("Pipeline crashed");

        println!("Report summary: {:?}", result.report.summary);

        assert!(
            result.success,
            "Alignment should succeed for overlapping images"
        );
    }
}
