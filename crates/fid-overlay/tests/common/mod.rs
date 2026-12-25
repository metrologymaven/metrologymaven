use fid_scan_cmp::band::{Error as BinError, ScalarField};
use fid_types::Digest;

pub struct TestDispatch<'a>(pub ScalarField<'a>);
impl fid_overlay::cmap::rebin::Command for TestDispatch<'_> {
    fn compare_surface_bin(
        &self,
        field: &str,
        expected: Digest,
        bands: &fid_scan_cmp::band::BandSet,
        cancel: &dyn Fn() -> bool,
    ) -> std::result::Result<fid_scan_cmp::band::Binned, BinError> {
        assert_eq!(field, "dev1");
        assert_eq!(expected, self.0.digest);
        fid_scan_cmp::band::surface_bin_cancellable(self.0, bands, None, cancel)
    }
}
