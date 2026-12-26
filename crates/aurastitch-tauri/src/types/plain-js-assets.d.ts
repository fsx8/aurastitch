// The standalone viewer asset is plain (untyped) JavaScript shipped inside the
// CLI crate; only tests import it directly. Scoped ambient declaration so tsc
// does not flag the import (the test treats it as an opaque handle).
declare module "*/assets/web_viewer/viewer.js";
