use std::{
    collections::BTreeMap,
    io::Read as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::process::CommandExt as _;

use anyhow::Context as _;
use aurastitch_core::seam::SeamFinder as _;

use aurastitch_core::render::TiledOutput;

const EXTERNAL_TOOL_TIMEOUT: Duration = Duration::from_secs(120);
const VERSION_QUERY_TIMEOUT: Duration = Duration::from_secs(5);

fn apply_external_tool_env(cmd: &mut Command) {
    let keep = ["PATH", "HOME", "USERPROFILE", "TMPDIR", "TEMP", "TMP"];
    let vals: Vec<(String, std::ffi::OsString)> = keep
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| ((*name).to_string(), value)))
        .collect();
    cmd.env_clear();
    for (name, value) in vals {
        cmd.env(name, value);
    }
}

/// Run a command capturing piped stdout/stderr with draining reader threads
/// and enforce a wall-clock timeout.
///
/// The reader threads are essential: without them a child that writes more
/// than the OS pipe buffer while the parent only polls `try_wait()` deadlocks
/// until the timeout fires. The command's environment must be fully configured
/// by the caller before invoking this helper.
pub fn run_with_output_timeout(
    cmd: &mut Command,
    timeout: Duration,
    what: &str,
) -> anyhow::Result<Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    // Own process group so the timeout kill reaches children the command
    // spawned — otherwise they outlive the kill and hold the pipes open.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().with_context(|| format!("spawn {what}"))?;
    let mut stdout_handle = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            out.read_to_end(&mut buf).map(|_| buf)
        })
    });
    let mut stderr_handle = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            err.read_to_end(&mut buf).map(|_| buf)
        })
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout_handle
                .take()
                .map(|h| h.join().unwrap_or_else(|_| Ok(Vec::new())))
                .transpose()?
                .unwrap_or_default();
            let stderr = stderr_handle
                .take()
                .map(|h| h.join().unwrap_or_else(|_| Ok(Vec::new())))
                .transpose()?
                .unwrap_or_default();
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }
        if start.elapsed() >= timeout {
            #[cfg(unix)]
            {
                // Safety: the command was spawned with `process_group(0)`, so
                // the negative-pid signal targets its private process group.
                unsafe {
                    let _ = libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_handle.take() {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle.take() {
                let _ = h.join();
            }
            anyhow::bail!("{what} timed out after {}ms", timeout.as_millis());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn run_command_output_timeout(cmd: &mut Command, timeout: Duration) -> anyhow::Result<Output> {
    apply_external_tool_env(cmd);
    run_with_output_timeout(cmd, timeout, "external tool")
}

/// Seam finder plugin API major version required by the host.
///
/// v2 (ADR-0032): `SeamContext` gained the `constraints` field
/// (hard seam-constraint pins). Adding a struct field is source-breaking for
/// out-of-tree plugin constructors, so the major is bumped; the plugins
/// update their `supported_api_majors` accordingly. Owner decision
/// 2026-10-16: there is no out-of-tree plugin
/// ecosystem — the bump is the clean bookkeeping move, and the plugin
/// contract for v2 is that seam finders MAY ignore `constraints` (the
/// built-in `simple` finder does; constraints require the optimum mode).
pub const SEAM_FINDER_API_MAJOR: u32 = 2;

/// Semantic mask plugin API major version required by the host.
pub const SEMANTIC_MASK_API_MAJOR: u32 = 1;

/// Blend adapter plugin API major version required by the host.
pub const BLEND_ADAPTER_API_MAJOR: u32 = 1;

/// Control point generator plugin API major version required by the host.
pub const CP_GENERATOR_API_MAJOR: u32 = 1;

/// Descriptor for seam finder plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeamFinderPluginDescriptor {
    /// Stable plugin ID.
    ///
    /// Convention: include a version in the ID (e.g. `seam:foo-v1`).
    pub id: &'static str,
    /// Supported seam-finder API major versions.
    pub supported_api_majors: &'static [u32],
    /// Bump when deterministic outputs change.
    ///
    /// This value is included in cache keys to prevent reusing incompatible cached results.
    pub output_version: u32,
    /// Optional capability strings for feature gating.
    pub capabilities: &'static [&'static str],
}

impl SeamFinderPluginDescriptor {
    pub fn supports_api_major(&self, major: u32) -> bool {
        self.supported_api_majors.contains(&major)
    }

    /// A stable signature included in cache keys.
    pub fn cache_signature(&self, negotiated_api_major: u32) -> String {
        format!(
            "{};api_major={};out_v={}",
            self.id, negotiated_api_major, self.output_version
        )
    }
}

/// Resolved seam plugin + negotiated API version.
#[derive(Clone)]
pub struct ResolvedSeamFinderPlugin {
    pub plugin: Arc<dyn SeamFinderPlugin>,
    pub descriptor: SeamFinderPluginDescriptor,
    pub negotiated_api_major: u32,
}

impl std::fmt::Debug for ResolvedSeamFinderPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedSeamFinderPlugin")
            .field("id", &self.descriptor.id)
            .field("negotiated_api_major", &self.negotiated_api_major)
            .field("output_version", &self.descriptor.output_version)
            .finish()
    }
}

pub trait SeamFinderPlugin: Send + Sync {
    fn descriptor(&self) -> SeamFinderPluginDescriptor;
    fn compute_seam(
        &self,
        ctx: &aurastitch_core::seam::SeamContext<'_>,
    ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error>;
}

/// Descriptor for semantic mask plugins.
///
/// Convention: include a version in the ID (e.g. `semantic:foo-v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticMaskPluginDescriptor {
    /// Stable plugin ID.
    pub id: &'static str,
    /// Supported semantic-mask API major versions.
    pub supported_api_majors: &'static [u32],
    /// Bump when deterministic outputs change.
    pub output_version: u32,
    /// Optional capability strings for feature gating.
    pub capabilities: &'static [&'static str],
}

impl SemanticMaskPluginDescriptor {
    pub fn supports_api_major(&self, major: u32) -> bool {
        self.supported_api_majors.contains(&major)
    }

    /// A stable signature included in cache keys.
    pub fn cache_signature(&self, negotiated_api_major: u32) -> String {
        format!(
            "{};api_major={};out_v={}",
            self.id, negotiated_api_major, self.output_version
        )
    }
}

#[derive(Debug, Clone)]
pub struct SemanticMaskContext<'a> {
    pub images: &'a [image::DynamicImage],
    /// Stable per-image IDs matching the host project.
    ///
    /// Plugins should key their outputs by these IDs (not by slice index).
    pub image_ids: &'a [u32],
}

// ---
// Blend adapters

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPinV1 {
    pub executable: PathBuf,
    /// The version the user pinned. Without one the tool is never verified.
    pub pinned_version: Option<String>,
    /// A version the project requires on top of the user's pin.
    pub project_version: Option<String>,
    /// Arguments used to query the tool version.
    ///
    /// If empty, callers should treat it as `["--version"]`.
    pub version_args: Vec<String>,
}

/// Descriptor for blend adapter plugins.
///
/// Convention: include a version in the ID (e.g. `blend:enblend-v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlendAdapterPluginDescriptor {
    pub id: &'static str,
    pub supported_api_majors: &'static [u32],
    /// Bump when deterministic outputs change.
    pub output_version: u32,
    pub capabilities: &'static [&'static str],
    /// External tool IDs used by this adapter (for pinning + compatibility reports).
    pub tool_ids: &'static [&'static str],
}

impl BlendAdapterPluginDescriptor {
    pub fn supports_api_major(&self, major: u32) -> bool {
        self.supported_api_majors.contains(&major)
    }

    pub fn cache_signature(&self, negotiated_api_major: u32) -> String {
        format!(
            "{};api_major={};out_v={}",
            self.id, negotiated_api_major, self.output_version
        )
    }
}

#[derive(Debug, Clone)]
pub struct BlendAdapterContext<'a> {
    pub project_dir: &'a Path,
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [aurastitch_core::types::CameraPose],
    pub editor: &'a aurastitch_core::panorama::EditorState,
    pub masks: &'a BTreeMap<u32, aurastitch_core::render::MaskImage>,
    pub exposure: Option<&'a aurastitch_core::photometric::exposure::ExposureResult>,
    pub seam: Option<&'a aurastitch_core::seam::SeamMap>,
    pub vignetting: Option<&'a aurastitch_core::photometric::vignetting::VignettingResult>,
    pub viewpoint_plane_axis: &'a str,

    /// Directory for deterministic intermediate artifacts.
    pub scratch_dir: &'a Path,

    /// External tools configuration (pinned versions + executable paths).
    pub tool_pins: &'a BTreeMap<String, ToolPinV1>,

    /// Explicit user confirmation for running non-deterministic adapters.
    pub allow_nondeterministic: bool,
}

pub trait BlendAdapterPlugin: Send + Sync {
    fn descriptor(&self) -> BlendAdapterPluginDescriptor;

    /// Blend into `out`.
    ///
    /// Implementations should call `out.init()`.
    ///
    /// Returns a best-effort machine-readable run record; the host may attach additional
    /// input/output digests.
    fn blend_to_output(
        &self,
        ctx: &BlendAdapterContext<'_>,
        out: &mut dyn TiledOutput,
    ) -> anyhow::Result<aurastitch_metrics::PluginRunRecordV1>;
}

#[derive(Clone)]
pub struct ResolvedBlendAdapterPlugin {
    pub plugin: Arc<dyn BlendAdapterPlugin>,
    pub descriptor: BlendAdapterPluginDescriptor,
    pub negotiated_api_major: u32,
}

impl std::fmt::Debug for ResolvedBlendAdapterPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedBlendAdapterPlugin")
            .field("id", &self.descriptor.id)
            .field("negotiated_api_major", &self.negotiated_api_major)
            .field("output_version", &self.descriptor.output_version)
            .finish()
    }
}

// ---
// Control point generators

/// Descriptor for control point generator plugins.
///
/// Convention: include a version in the ID (e.g. `cpgen:foo-v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPointGeneratorPluginDescriptor {
    pub id: &'static str,
    pub supported_api_majors: &'static [u32],
    pub output_version: u32,
    pub capabilities: &'static [&'static str],
    pub tool_ids: &'static [&'static str],
}

impl ControlPointGeneratorPluginDescriptor {
    pub fn supports_api_major(&self, major: u32) -> bool {
        self.supported_api_majors.contains(&major)
    }

    pub fn cache_signature(&self, negotiated_api_major: u32) -> String {
        format!(
            "{};api_major={};out_v={}",
            self.id, negotiated_api_major, self.output_version
        )
    }
}

#[derive(Debug, Clone)]
pub struct ControlPointGeneratorContext<'a> {
    pub project_dir: &'a Path,
    pub images: &'a [image::DynamicImage],
    pub image_ids: &'a [u32],
    /// Requested image-id pairs (i,j) where i<j.
    pub requested_pairs: &'a [(u32, u32)],
    pub scratch_dir: &'a Path,
    pub tool_pins: &'a BTreeMap<String, ToolPinV1>,

    /// Explicit user confirmation for running non-deterministic adapters.
    pub allow_nondeterministic: bool,
}

#[derive(Debug, Clone)]
pub struct ControlPointGeneratorOutput {
    pub control_points: aurastitch_core::control_points::ControlPoints,
    pub diagnostics: Vec<String>,
    pub run_record: aurastitch_metrics::PluginRunRecordV1,
}

pub trait ControlPointGeneratorPlugin: Send + Sync {
    fn descriptor(&self) -> ControlPointGeneratorPluginDescriptor;

    fn generate_control_points(
        &self,
        ctx: &ControlPointGeneratorContext<'_>,
    ) -> anyhow::Result<ControlPointGeneratorOutput>;
}

#[derive(Clone)]
pub struct ResolvedControlPointGeneratorPlugin {
    pub plugin: Arc<dyn ControlPointGeneratorPlugin>,
    pub descriptor: ControlPointGeneratorPluginDescriptor,
    pub negotiated_api_major: u32,
}

impl std::fmt::Debug for ResolvedControlPointGeneratorPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedControlPointGeneratorPlugin")
            .field("id", &self.descriptor.id)
            .field("negotiated_api_major", &self.negotiated_api_major)
            .field("output_version", &self.descriptor.output_version)
            .finish()
    }
}

pub trait SemanticMaskPlugin: Send + Sync {
    fn descriptor(&self) -> SemanticMaskPluginDescriptor;

    /// Compute RGB masks (R=exclude, G=include preference, B unused).
    ///
    /// Returned entries must be in image space and match the dimensions of the corresponding input
    /// image. Keys are `image_id` values from [`SemanticMaskContext::image_ids`].
    fn compute_masks(
        &self,
        ctx: &SemanticMaskContext<'_>,
    ) -> Result<BTreeMap<u32, aurastitch_core::render::MaskImage>, aurastitch_core::Error>;
}

/// Resolved semantic plugin + negotiated API version.
#[derive(Clone)]
pub struct ResolvedSemanticMaskPlugin {
    pub plugin: Arc<dyn SemanticMaskPlugin>,
    pub descriptor: SemanticMaskPluginDescriptor,
    pub negotiated_api_major: u32,
}

impl std::fmt::Debug for ResolvedSemanticMaskPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedSemanticMaskPlugin")
            .field("id", &self.descriptor.id)
            .field("negotiated_api_major", &self.negotiated_api_major)
            .field("output_version", &self.descriptor.output_version)
            .finish()
    }
}

/// The fields every plugin descriptor exposes for API negotiation. Keeps the
/// shared resolver generic over the four plugin families.
trait PluginDescriptorInfo {
    fn plugin_id(&self) -> &'static str;
    fn api_majors(&self) -> &'static [u32];
    fn supports_major(&self, major: u32) -> bool;
}

macro_rules! impl_descriptor_info {
    ($($desc:ty),* $(,)?) => {
        $(
            impl PluginDescriptorInfo for $desc {
                fn plugin_id(&self) -> &'static str { self.id }
                fn api_majors(&self) -> &'static [u32] { self.supported_api_majors }
                fn supports_major(&self, major: u32) -> bool { self.supports_api_major(major) }
            }
        )*
    };
}

impl_descriptor_info!(
    SeamFinderPluginDescriptor,
    SemanticMaskPluginDescriptor,
    BlendAdapterPluginDescriptor,
    ControlPointGeneratorPluginDescriptor,
);

/// Shared alias-lookup + API-negotiation core behind every
/// `*_by_id_with_api` wrapper: normalize through the alias table, resolve,
/// require the requested API major.
fn resolve_by_id_with_api<P: ?Sized, D, R>(
    table: &std::collections::BTreeMap<String, Arc<P>>,
    aliases: &BTreeMap<String, String>,
    kind_label: &str,
    requested: &str,
    required_api_major: u32,
    descriptor_of: for<'a> fn(&'a P) -> D,
    to_resolved: impl FnOnce(Arc<P>, D, u32) -> R,
) -> anyhow::Result<R>
where
    D: PluginDescriptorInfo,
{
    let requested = requested.trim();
    let id = aliases
        .get(requested)
        .map(|s| s.as_str())
        .unwrap_or(requested);
    let plugin = table
        .get(id)
        .cloned()
        .with_context(|| format!("unknown {kind_label} id={requested} (normalized={id})"))?;
    let desc = descriptor_of(&plugin);
    if !desc.supports_major(required_api_major) {
        anyhow::bail!(
            "incompatible {kind_label} id={} (requested={} normalized={}): requires api_major={} but plugin supports {:?}",
            desc.plugin_id(),
            requested,
            id,
            required_api_major,
            desc.api_majors()
        );
    }
    Ok(to_resolved(plugin, desc, required_api_major))
}

fn seam_descriptor(p: &dyn SeamFinderPlugin) -> SeamFinderPluginDescriptor {
    p.descriptor()
}
fn semantic_descriptor(p: &dyn SemanticMaskPlugin) -> SemanticMaskPluginDescriptor {
    p.descriptor()
}
fn blend_descriptor(p: &dyn BlendAdapterPlugin) -> BlendAdapterPluginDescriptor {
    p.descriptor()
}
fn cpgen_descriptor(p: &dyn ControlPointGeneratorPlugin) -> ControlPointGeneratorPluginDescriptor {
    p.descriptor()
}

#[derive(Clone)]
pub struct PluginRegistry {
    seam: BTreeMap<String, Arc<dyn SeamFinderPlugin>>,
    seam_aliases: BTreeMap<String, String>,

    semantic: BTreeMap<String, Arc<dyn SemanticMaskPlugin>>,
    semantic_aliases: BTreeMap<String, String>,

    blend: BTreeMap<String, Arc<dyn BlendAdapterPlugin>>,
    blend_aliases: BTreeMap<String, String>,

    cpgen: BTreeMap<String, Arc<dyn ControlPointGeneratorPlugin>>,
    cpgen_aliases: BTreeMap<String, String>,
}

impl std::fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginRegistry")
            .field("seam_ids", &self.seam.keys().collect::<Vec<_>>())
            .field("seam_aliases", &self.seam_aliases)
            .field("semantic_ids", &self.semantic.keys().collect::<Vec<_>>())
            .field("semantic_aliases", &self.semantic_aliases)
            .field("blend_ids", &self.blend.keys().collect::<Vec<_>>())
            .field("blend_aliases", &self.blend_aliases)
            .field("cpgen_ids", &self.cpgen.keys().collect::<Vec<_>>())
            .field("cpgen_aliases", &self.cpgen_aliases)
            .finish()
    }
}

impl Default for PluginRegistry {
    fn default() -> Self {
        let mut r = Self {
            seam: BTreeMap::new(),
            seam_aliases: BTreeMap::new(),

            semantic: BTreeMap::new(),
            semantic_aliases: BTreeMap::new(),

            blend: BTreeMap::new(),
            blend_aliases: BTreeMap::new(),

            cpgen: BTreeMap::new(),
            cpgen_aliases: BTreeMap::new(),
        };
        r.register_seam(SimpleSeamFinderPlugin);
        r.register_seam(GraphCutSeamFinderPlugin);
        r.register_seam_alias("simple", "seam:simple-v1");
        r.register_seam_alias("simple-v1", "seam:simple-v1");
        r.register_seam_alias("graphcut", "seam:graphcut-v1");
        r.register_seam_alias("graphcut-v1", "seam:graphcut-v1");

        // Optional offline semantic mask plugins. Default to a tiny no-op plugin so the
        // plumbing can be exercised without bundling an ML runtime.
        r.register_semantic(EmptySemanticMaskPlugin);
        r.register_semantic_alias("empty", "semantic:empty-v1");
        r.register_semantic_alias("empty-v1", "semantic:empty-v1");

        // Optional external adapters.
        r.register_blend(EnblendBlendAdapterPlugin);
        r.register_blend_alias("enblend", "blend:enblend-v1");
        r.register_blend_alias("enblend-v1", "blend:enblend-v1");

        r.register_cpgen(ExternalJsonControlPointGeneratorPlugin);
        r.register_cpgen_alias("external-json", "cpgen:external-json-v1");
        r.register_cpgen_alias("json", "cpgen:external-json-v1");
        r.register_cpgen_alias("external-json-v1", "cpgen:external-json-v1");
        r.register_cpgen(EmptyControlPointGeneratorPlugin);
        r.register_cpgen_alias("empty", "cpgen:empty-v1");
        r.register_cpgen_alias("empty-v1", "cpgen:empty-v1");
        r
    }
}

impl PluginRegistry {
    pub fn register_seam(&mut self, plugin: impl SeamFinderPlugin + 'static) {
        let id = plugin.descriptor().id.to_string();
        self.seam.insert(id, Arc::new(plugin));
    }

    pub fn register_seam_alias(&mut self, from: &str, to: &str) {
        self.seam_aliases.insert(from.to_string(), to.to_string());
    }

    pub fn seam_by_id(&self, requested: &str) -> anyhow::Result<Arc<dyn SeamFinderPlugin>> {
        Ok(self
            .seam_by_id_with_api(requested, SEAM_FINDER_API_MAJOR)?
            .plugin)
    }

    pub fn seam_by_id_with_api(
        &self,
        requested: &str,
        required_api_major: u32,
    ) -> anyhow::Result<ResolvedSeamFinderPlugin> {
        resolve_by_id_with_api(
            &self.seam,
            &self.seam_aliases,
            "seam plugin",
            requested,
            required_api_major,
            seam_descriptor as for<'a> fn(&'a dyn SeamFinderPlugin) -> SeamFinderPluginDescriptor,
            |plugin: Arc<dyn SeamFinderPlugin>, descriptor, negotiated_api_major| {
                ResolvedSeamFinderPlugin {
                    plugin,
                    descriptor,
                    negotiated_api_major,
                }
            },
        )
    }

    pub fn seam_ids(&self) -> Vec<String> {
        self.seam.keys().cloned().collect()
    }

    pub fn register_semantic(&mut self, plugin: impl SemanticMaskPlugin + 'static) {
        let id = plugin.descriptor().id.to_string();
        self.semantic.insert(id, Arc::new(plugin));
    }

    pub fn register_semantic_alias(&mut self, from: &str, to: &str) {
        self.semantic_aliases
            .insert(from.to_string(), to.to_string());
    }

    pub fn semantic_by_id(&self, requested: &str) -> anyhow::Result<Arc<dyn SemanticMaskPlugin>> {
        Ok(self
            .semantic_by_id_with_api(requested, SEMANTIC_MASK_API_MAJOR)?
            .plugin)
    }

    pub fn semantic_by_id_with_api(
        &self,
        requested: &str,
        required_api_major: u32,
    ) -> anyhow::Result<ResolvedSemanticMaskPlugin> {
        resolve_by_id_with_api(
            &self.semantic,
            &self.semantic_aliases,
            "semantic plugin",
            requested,
            required_api_major,
            semantic_descriptor
                as for<'a> fn(&'a dyn SemanticMaskPlugin) -> SemanticMaskPluginDescriptor,
            |plugin: Arc<dyn SemanticMaskPlugin>, descriptor, negotiated_api_major| {
                ResolvedSemanticMaskPlugin {
                    plugin,
                    descriptor,
                    negotiated_api_major,
                }
            },
        )
    }

    pub fn semantic_ids(&self) -> Vec<String> {
        self.semantic.keys().cloned().collect()
    }

    pub fn register_blend(&mut self, plugin: impl BlendAdapterPlugin + 'static) {
        let id = plugin.descriptor().id.to_string();
        self.blend.insert(id, Arc::new(plugin));
    }

    pub fn register_blend_alias(&mut self, from: &str, to: &str) {
        self.blend_aliases.insert(from.to_string(), to.to_string());
    }

    pub fn blend_by_id_with_api(
        &self,
        requested: &str,
        required_api_major: u32,
    ) -> anyhow::Result<ResolvedBlendAdapterPlugin> {
        resolve_by_id_with_api(
            &self.blend,
            &self.blend_aliases,
            "blend adapter",
            requested,
            required_api_major,
            blend_descriptor
                as for<'a> fn(&'a dyn BlendAdapterPlugin) -> BlendAdapterPluginDescriptor,
            |plugin: Arc<dyn BlendAdapterPlugin>, descriptor, negotiated_api_major| {
                ResolvedBlendAdapterPlugin {
                    plugin,
                    descriptor,
                    negotiated_api_major,
                }
            },
        )
    }

    pub fn blend_ids(&self) -> Vec<String> {
        self.blend.keys().cloned().collect()
    }

    pub fn register_cpgen(&mut self, plugin: impl ControlPointGeneratorPlugin + 'static) {
        let id = plugin.descriptor().id.to_string();
        self.cpgen.insert(id, Arc::new(plugin));
    }

    pub fn register_cpgen_alias(&mut self, from: &str, to: &str) {
        self.cpgen_aliases.insert(from.to_string(), to.to_string());
    }

    pub fn cpgen_by_id_with_api(
        &self,
        requested: &str,
        required_api_major: u32,
    ) -> anyhow::Result<ResolvedControlPointGeneratorPlugin> {
        resolve_by_id_with_api(
            &self.cpgen,
            &self.cpgen_aliases,
            "cp generator",
            requested,
            required_api_major,
            cpgen_descriptor
                as for<'a> fn(
                    &'a dyn ControlPointGeneratorPlugin,
                ) -> ControlPointGeneratorPluginDescriptor,
            |plugin: Arc<dyn ControlPointGeneratorPlugin>, descriptor, negotiated_api_major| {
                ResolvedControlPointGeneratorPlugin {
                    plugin,
                    descriptor,
                    negotiated_api_major,
                }
            },
        )
    }

    pub fn cpgen_ids(&self) -> Vec<String> {
        self.cpgen.keys().cloned().collect()
    }
}

struct SimpleSeamFinderPlugin;
struct GraphCutSeamFinderPlugin;
struct EmptySemanticMaskPlugin;
struct EnblendBlendAdapterPlugin;
struct ExternalJsonControlPointGeneratorPlugin;
struct EmptyControlPointGeneratorPlugin;

impl SeamFinderPlugin for SimpleSeamFinderPlugin {
    fn descriptor(&self) -> SeamFinderPluginDescriptor {
        SeamFinderPluginDescriptor {
            id: "seam:simple-v1",
            supported_api_majors: &[SEAM_FINDER_API_MAJOR],
            output_version: 1,
            capabilities: &["deterministic"],
        }
    }

    fn compute_seam(
        &self,
        ctx: &aurastitch_core::seam::SeamContext<'_>,
    ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error> {
        aurastitch_core::seam::simple::SimpleSeamFinder.compute_seam(ctx)
    }
}

impl SeamFinderPlugin for GraphCutSeamFinderPlugin {
    fn descriptor(&self) -> SeamFinderPluginDescriptor {
        SeamFinderPluginDescriptor {
            id: "seam:graphcut-v1",
            supported_api_majors: &[SEAM_FINDER_API_MAJOR],
            output_version: 1,
            capabilities: &["deterministic"],
        }
    }

    fn compute_seam(
        &self,
        ctx: &aurastitch_core::seam::SeamContext<'_>,
    ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error> {
        aurastitch_core::seam::optimum::OptimumSeamFinder.compute_seam(ctx)
    }
}

impl SemanticMaskPlugin for EmptySemanticMaskPlugin {
    fn descriptor(&self) -> SemanticMaskPluginDescriptor {
        SemanticMaskPluginDescriptor {
            id: "semantic:empty-v1",
            supported_api_majors: &[SEMANTIC_MASK_API_MAJOR],
            output_version: 1,
            capabilities: &["deterministic", "no-op"],
        }
    }

    fn compute_masks(
        &self,
        _ctx: &SemanticMaskContext<'_>,
    ) -> Result<BTreeMap<u32, aurastitch_core::render::MaskImage>, aurastitch_core::Error> {
        Ok(BTreeMap::new())
    }
}

impl EnblendBlendAdapterPlugin {
    fn tool_pin<'a>(
        ctx: &'a BlendAdapterContext<'_>,
        tool_id: &str,
    ) -> anyhow::Result<&'a ToolPinV1> {
        ctx.tool_pins
            .get(tool_id)
            .with_context(|| format!("missing external tool pin for tool_id='{tool_id}'"))
    }

    fn render_warped_layer_rgba8(
        img: &image::DynamicImage,
        cam: &aurastitch_core::types::CameraPose,
        editor: &aurastitch_core::panorama::EditorState,
        mask: Option<&aurastitch_core::render::MaskImage>,
        exposure: Option<&aurastitch_core::photometric::exposure::ExposureResult>,
        img_idx: usize,
        plane_axis: &str,
    ) -> anyhow::Result<image::RgbaImage> {
        let (out_w, out_h) = editor.output_size();
        let src_rgba = img.to_rgba8();
        let (src_w, src_h) = (src_rgba.width(), src_rgba.height());

        let global_rot = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
        );
        let global_rot_inv = global_rot.transpose();
        let rot_world_from_cam = aurastitch_core::render::camera_rotation_matrix(cam);

        let gain = aurastitch_core::photometric::clip::SampleGain::new(
            exposure.map_or(&[], |e| e.gains.as_slice()),
            img_idx,
            aurastitch_core::photometric::clip::clips_at_white(img),
        );

        let mut out = image::RgbaImage::new(out_w, out_h);
        for y in 0..out_h {
            for x in 0..out_w {
                let wdir = aurastitch_core::render::world_direction_for_output_with_editor(
                    editor,
                    &global_rot_inv,
                    x,
                    y,
                );
                let Some((sx, sy)) = aurastitch_core::render::project_world_dir_to_pixel(
                    &rot_world_from_cam,
                    cam,
                    src_w,
                    src_h,
                    wdir,
                    plane_axis,
                ) else {
                    out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                    continue;
                };

                if let Some(m) = mask {
                    // Nearest-neighbor mask sampling in source image space.
                    let mx =
                        (sx.round() as i64).clamp(0, (m.width.saturating_sub(1)) as i64) as u32;
                    let my =
                        (sy.round() as i64).clamp(0, (m.height.saturating_sub(1)) as i64) as u32;
                    let idx = ((my as usize) * (m.width as usize) + (mx as usize)) * 3;
                    if idx + 2 < m.values.len() {
                        let r = m.values[idx];
                        if r >= 128 {
                            out.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                            continue;
                        }
                    }
                }

                let rgb = aurastitch_core::render::sample_bilinear_rgba8(&src_rgba, sx, sy);
                let mut px = [0u8; 4];
                // Gains are linear-light factors.
                let sample = rgb.map(|v| aurastitch_core::hdr::srgb_to_linear((v / 255.0) as f32));
                for (out, v) in px.iter_mut().zip(gain.apply(sample, sample)) {
                    *out = aurastitch_core::color::transfer::linear_f32_to_srgb_u8(v);
                }
                px[3] = 255;
                out.put_pixel(x, y, image::Rgba(px));
            }
        }
        Ok(out)
    }
}

impl BlendAdapterPlugin for EnblendBlendAdapterPlugin {
    fn descriptor(&self) -> BlendAdapterPluginDescriptor {
        BlendAdapterPluginDescriptor {
            id: "blend:enblend-v1",
            supported_api_majors: &[BLEND_ADAPTER_API_MAJOR],
            output_version: 1,
            capabilities: &["external", "legacy"],
            tool_ids: &["enblend"],
        }
    }

    fn blend_to_output(
        &self,
        ctx: &BlendAdapterContext<'_>,
        out: &mut dyn TiledOutput,
    ) -> anyhow::Result<aurastitch_metrics::PluginRunRecordV1> {
        let desc = self.descriptor();
        let pin = Self::tool_pin(ctx, "enblend")?;
        let exe = &pin.executable;
        anyhow::ensure!(
            !exe.as_os_str().is_empty(),
            "enblend executable path is empty"
        );

        std::fs::create_dir_all(ctx.scratch_dir)
            .with_context(|| format!("create {}", ctx.scratch_dir.display()))?;

        // Query tool version. A failed query is recorded for the run record but
        // can never satisfy the determinism pin (see verify_tool_pin).
        let pinned = pin.pinned_version.clone();
        let (reported_version, non_det_reason) =
            verify_tool_pin(query_tool_version(exe, &pin.version_args), pin);
        let deterministic = non_det_reason.is_none();
        if !deterministic && !ctx.allow_nondeterministic {
            anyhow::bail!(
                "refuse to run non-deterministic blend adapter ({}): {}; pin the tool version in adapters.json or enable allow_nondeterministic",
                desc.id,
                non_det_reason
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string())
            );
        }

        // Render deterministic intermediate inputs.
        let (w, h) = ctx.editor.output_size();
        let mut layer_paths: Vec<PathBuf> = Vec::with_capacity(ctx.images.len());
        for (idx, img) in ctx.images.iter().enumerate() {
            let mask = ctx.masks.get(&(idx as u32));
            let layer = Self::render_warped_layer_rgba8(
                img,
                ctx.cameras
                    .get(idx)
                    .ok_or_else(|| anyhow::anyhow!("camera count mismatch"))?,
                ctx.editor,
                mask,
                ctx.exposure,
                idx,
                ctx.viewpoint_plane_axis,
            )?;
            let p = ctx.scratch_dir.join(format!("layer_{idx:03}.png"));
            image::DynamicImage::ImageRgba8(layer)
                .save(&p)
                .with_context(|| format!("write {}", p.display()))?;
            layer_paths.push(p);
        }

        let out_path = ctx.scratch_dir.join("out.png");
        // Minimal enblend-like invocation: enblend -o out.png layer_000.png ...
        let mut cmd = Command::new(exe);
        cmd.arg("-o").arg(&out_path);
        for p in &layer_paths {
            cmd.arg(p);
        }
        let args_for_manifest: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let outp = run_command_output_timeout(&mut cmd, EXTERNAL_TOOL_TIMEOUT)
            .with_context(|| format!("run {}", exe.display()))?;
        if !outp.status.success() {
            anyhow::bail!(
                "enblend failed (status={}): {}",
                outp.status,
                String::from_utf8_lossy(&outp.stderr)
            );
        }

        let blended = image::open(&out_path)
            .with_context(|| format!("open {}", out_path.display()))?
            .to_rgba8();
        anyhow::ensure!(
            blended.width() == w && blended.height() == h,
            "enblend output size mismatch: got {}x{} expected {}x{}",
            blended.width(),
            blended.height(),
            w,
            h
        );
        out.init(w, h)
            .map_err(|e| anyhow::anyhow!("tiled output init: {e}"))?;
        out.write_tile_rgba8(0, 0, w, h, blended.as_raw())
            .map_err(|e| anyhow::anyhow!("tiled output write: {e}"))?;

        let mut rec = aurastitch_metrics::PluginRunRecordV1::new(
            aurastitch_metrics::PluginRunKind::BlendAdapter,
            desc.id,
            BLEND_ADAPTER_API_MAJOR,
            desc.output_version,
        );
        rec.cache_signature = Some(desc.cache_signature(BLEND_ADAPTER_API_MAJOR));
        rec.capabilities = desc.capabilities.iter().map(|s| (*s).to_string()).collect();
        rec.tool_versions
            .push(aurastitch_metrics::ToolVersionRecordV1 {
                tool_id: "enblend".to_string(),
                executable: Some(exe.display().to_string()),
                reported_version: Some(reported_version),
                pinned_version: pinned,
                verified: deterministic,
            });
        rec.args = args_for_manifest;
        rec.deterministic = deterministic;
        rec.non_determinism_reason = non_det_reason;
        Ok(rec)
    }
}

impl ControlPointGeneratorPlugin for ExternalJsonControlPointGeneratorPlugin {
    fn descriptor(&self) -> ControlPointGeneratorPluginDescriptor {
        ControlPointGeneratorPluginDescriptor {
            id: "cpgen:external-json-v1",
            supported_api_majors: &[CP_GENERATOR_API_MAJOR],
            output_version: 1,
            capabilities: &["external", "json-contract"],
            tool_ids: &["cpgen-json"],
        }
    }

    fn generate_control_points(
        &self,
        ctx: &ControlPointGeneratorContext<'_>,
    ) -> anyhow::Result<ControlPointGeneratorOutput> {
        #[derive(serde::Serialize)]
        struct InputImageV1 {
            image_id: u32,
            path: String,
            width: u32,
            height: u32,
        }

        #[derive(serde::Serialize)]
        struct InputManifestV1 {
            version: u32,
            requested_pairs: Vec<(u32, u32)>,
            images: Vec<InputImageV1>,
        }

        #[derive(serde::Deserialize)]
        struct OutputControlPointV1 {
            #[serde(default)]
            id: Option<String>,
            image_i: u32,
            image_j: u32,
            point_i: [f64; 2],
            point_j: [f64; 2],
            #[serde(default)]
            enabled: Option<bool>,
            #[serde(default)]
            weight: Option<f64>,
        }

        #[derive(serde::Deserialize)]
        struct OutputManifestV1 {
            version: u32,
            #[serde(default)]
            diagnostics: Vec<String>,
            #[serde(default)]
            control_points: Vec<OutputControlPointV1>,
        }

        let desc = self.descriptor();
        let pin = ctx
            .tool_pins
            .get("cpgen-json")
            .with_context(|| "missing external tool pin for tool_id='cpgen-json'")?;
        let exe = &pin.executable;
        anyhow::ensure!(
            !exe.as_os_str().is_empty(),
            "cpgen-json executable path is empty"
        );

        std::fs::create_dir_all(ctx.scratch_dir)
            .with_context(|| format!("create {}", ctx.scratch_dir.display()))?;

        let pinned = pin.pinned_version.clone();
        let (reported_version, non_det_reason) =
            verify_tool_pin(query_tool_version(exe, &pin.version_args), pin);
        let deterministic = non_det_reason.is_none();
        if !deterministic && !ctx.allow_nondeterministic {
            anyhow::bail!(
                "refuse to run non-deterministic control-point adapter ({}): {}; pin the tool version in adapters.json or enable allow_nondeterministic",
                desc.id,
                non_det_reason
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string())
            );
        }

        let mut images: Vec<InputImageV1> = Vec::with_capacity(ctx.images.len());
        for (idx, img) in ctx.images.iter().enumerate() {
            let image_id = *ctx
                .image_ids
                .get(idx)
                .ok_or_else(|| anyhow::anyhow!("image_ids length mismatch"))?;
            let path = ctx
                .scratch_dir
                .join(format!("image_{idx:03}_id_{image_id}.png"));
            img.save(&path)
                .with_context(|| format!("write {}", path.display()))?;
            images.push(InputImageV1 {
                image_id,
                path: path.display().to_string(),
                width: img.width(),
                height: img.height(),
            });
        }

        let input_manifest = InputManifestV1 {
            version: 1,
            requested_pairs: ctx.requested_pairs.to_vec(),
            images,
        };
        let input_path = ctx.scratch_dir.join("cpgen_input.json");
        let output_path = ctx.scratch_dir.join("cpgen_output.json");
        std::fs::write(&input_path, serde_json::to_vec_pretty(&input_manifest)?)
            .with_context(|| format!("write {}", input_path.display()))?;

        let mut cmd = Command::new(exe);
        cmd.arg("--input").arg(&input_path);
        cmd.arg("--output").arg(&output_path);
        let args_for_manifest: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let out = run_command_output_timeout(&mut cmd, EXTERNAL_TOOL_TIMEOUT)
            .with_context(|| format!("run {}", exe.display()))?;
        if !out.status.success() {
            anyhow::bail!(
                "external cp generator failed (status={}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let output: OutputManifestV1 = serde_json::from_slice(
            &std::fs::read(&output_path)
                .with_context(|| format!("read {}", output_path.display()))?,
        )
        .with_context(|| format!("parse {}", output_path.display()))?;
        anyhow::ensure!(
            output.version == 1,
            "unsupported external cp generator output version {}",
            output.version
        );

        let points = output
            .control_points
            .into_iter()
            .map(|cp| aurastitch_core::control_points::ControlPoint {
                id: cp.id,
                image_i: cp.image_i,
                image_j: cp.image_j,
                point_i: cp.point_i,
                point_j: cp.point_j,
                enabled: cp.enabled,
                weight: cp.weight,
            })
            .collect();

        let mut rec = aurastitch_metrics::PluginRunRecordV1::new(
            aurastitch_metrics::PluginRunKind::ControlPointGenerator,
            desc.id,
            CP_GENERATOR_API_MAJOR,
            desc.output_version,
        );
        rec.cache_signature = Some(desc.cache_signature(CP_GENERATOR_API_MAJOR));
        rec.capabilities = desc.capabilities.iter().map(|s| (*s).to_string()).collect();
        rec.tool_versions
            .push(aurastitch_metrics::ToolVersionRecordV1 {
                tool_id: "cpgen-json".to_string(),
                executable: Some(exe.display().to_string()),
                reported_version: Some(reported_version),
                pinned_version: pinned,
                verified: deterministic,
            });
        rec.args = args_for_manifest;
        rec.deterministic = deterministic;
        rec.non_determinism_reason = non_det_reason;

        Ok(ControlPointGeneratorOutput {
            control_points: aurastitch_core::control_points::ControlPoints::V1(
                aurastitch_core::control_points::ControlPointsV1 { version: 1, points },
            ),
            diagnostics: output.diagnostics,
            run_record: rec,
        })
    }
}

impl ControlPointGeneratorPlugin for EmptyControlPointGeneratorPlugin {
    fn descriptor(&self) -> ControlPointGeneratorPluginDescriptor {
        ControlPointGeneratorPluginDescriptor {
            id: "cpgen:empty-v1",
            supported_api_majors: &[CP_GENERATOR_API_MAJOR],
            output_version: 1,
            capabilities: &["deterministic", "no-op"],
            tool_ids: &[],
        }
    }

    fn generate_control_points(
        &self,
        _ctx: &ControlPointGeneratorContext<'_>,
    ) -> anyhow::Result<ControlPointGeneratorOutput> {
        let desc = self.descriptor();
        let mut rec = aurastitch_metrics::PluginRunRecordV1::new(
            aurastitch_metrics::PluginRunKind::ControlPointGenerator,
            desc.id,
            CP_GENERATOR_API_MAJOR,
            desc.output_version,
        );
        rec.cache_signature = Some(desc.cache_signature(CP_GENERATOR_API_MAJOR));
        rec.capabilities = desc.capabilities.iter().map(|s| (*s).to_string()).collect();
        Ok(ControlPointGeneratorOutput {
            control_points: aurastitch_core::control_points::ControlPoints::V1(
                aurastitch_core::control_points::ControlPointsV1 {
                    version: 1,
                    points: Vec::new(),
                },
            ),
            diagnostics: Vec::new(),
            run_record: rec,
        })
    }
}

/// Numeric-component pin match: the pin's numeric components ("4.2" → [4, 2])
/// must be a numeric prefix of the reported version's components. Unlike a raw
/// substring `contains`, "4.2" does not verify "4.21" or "14.2.0", and text
/// around the version (banner text, install paths) cannot satisfy the pin.
/// Non-numeric suffixes on a component ("4.2beta") truncate that component's
/// numeric part.
fn version_pin_matches(reported: &str, pin: &str) -> bool {
    fn numeric_components(version: &str) -> Vec<u64> {
        let mut out = Vec::new();
        for segment in version.split(['.', '-', '+', ' ', '_']) {
            let digits: String = segment.chars().take_while(char::is_ascii_digit).collect();
            match digits.parse::<u64>() {
                // Skip a leading non-numeric token ("enblend 4.2", "v1.2");
                // once numbers have started, a non-numeric segment ends them.
                Ok(v) => out.push(v),
                Err(_) if out.is_empty() => continue,
                Err(_) => break,
            }
        }
        out
    }
    let pin_parts = numeric_components(pin);
    if pin_parts.is_empty() {
        return false;
    }
    let reported_parts = numeric_components(reported);
    reported_parts.len() >= pin_parts.len() && reported_parts[..pin_parts.len()] == pin_parts[..]
}

/// Shared determinism-pin gate for external tool adapters. Returns the
/// reported version and, unless the tool is verified, the reason why not. A
/// FAILED version query is recorded (with its "<unavailable: …>" text) but can
/// never verify a pin — the fallback text can contain pin-like numbers via the
/// install path. A successful query verifies through numeric-component
/// matching, against the user's pin and the version the project requires.
pub fn verify_tool_pin(query: anyhow::Result<String>, pin: &ToolPinV1) -> (String, Option<String>) {
    let (reported, query_ok) = match query {
        Ok(v) => (v, true),
        Err(e) => (format!("<unavailable: {e:#}>"), false),
    };
    let matches = |version: &str| query_ok && version_pin_matches(&reported, version.trim());
    let pinned = pin.pinned_version.as_deref().unwrap_or("");
    let reason = if pinned.trim().is_empty() {
        Some("tool version is not pinned".to_string())
    } else if !matches(pinned) {
        Some("tool version does not match pinned_version".to_string())
    } else {
        pin.project_version
            .as_deref()
            .filter(|version| !matches(version))
            .map(|version| {
                format!("tool version does not match '{version}', which the project requires")
            })
    };
    (reported, reason)
}

/// Asks a tool for its version, with a time limit and the reduced environment
/// of the adapter runs. Reads standard error when standard output is empty.
pub fn query_tool_version(exe: &Path, version_args: &[String]) -> anyhow::Result<String> {
    let args: Vec<String> = if version_args.is_empty() {
        vec!["--version".to_string()]
    } else {
        version_args.to_vec()
    };
    let mut cmd = Command::new(exe);
    cmd.args(&args);
    let out = run_command_output_timeout(&mut cmd, VERSION_QUERY_TIMEOUT)
        .with_context(|| format!("run {} {:?}", exe.display(), args))?;
    if !out.status.success() {
        anyhow::bail!(
            "{} {:?} failed (status={}): {}",
            exe.display(),
            args,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let version = if stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).trim().to_string()
    } else {
        stdout
    };
    anyhow::ensure!(!version.is_empty(), "version query returned no output");
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pin verification must be token-safe AND must never accept a failed
    /// query: substring containment wrongly verified "4.2" against
    /// "4.21"/"14.2.0", and the "<unavailable: run /opt/enblend-4.2/…>"
    /// fallback text could satisfy the pin via its install path.
    #[test]
    fn version_pin_verification_is_token_safe_and_query_gated() {
        fn verified(
            query: anyhow::Result<String>,
            pin: Option<&str>,
            project: Option<&str>,
        ) -> bool {
            let pin = ToolPinV1 {
                executable: PathBuf::from("tool"),
                pinned_version: pin.map(str::to_string),
                project_version: project.map(str::to_string),
                version_args: Vec::new(),
            };
            verify_tool_pin(query, &pin).1.is_none()
        }
        assert!(verified(Ok("enblend 4.2".into()), Some("4.2"), None));
        assert!(verified(Ok("4.2.1 (HEAD)".into()), Some("4.2"), None));
        assert!(verified(Ok("4.2.0-rc1".into()), Some("4.2"), None));
        assert!(!version_pin_matches("4.21", "4.2"));
        assert!(!version_pin_matches("14.2.0", "4.2"));
        assert!(!version_pin_matches("4", "4.2"));
        // A FAILED query can never verify, even when its error text happens to
        // contain the pin via an install path.
        let err = Err(anyhow::anyhow!(
            "run /opt/enblend-4.2/bin/enblend [\"--version\"]: boom"
        ));
        assert!(
            !verified(err, Some("4.2"), None),
            "unavailable query with a pin-bearing path must not verify"
        );
        // Empty / non-numeric pins never verify.
        assert!(!verified(Ok("4.2".into()), Some(""), None));
        assert!(!verified(Ok("4.2".into()), Some("latest"), None));
        assert!(!verified(Ok("4.2".into()), None, None));
        // The project adds a requirement; it never stands in for the user's pin.
        assert!(verified(Ok("4.2.1".into()), Some("4.2"), Some("4.2.1")));
        assert!(!verified(Ok("4.2.0".into()), Some("4.2"), Some("4.2.1")));
        assert!(!verified(Ok("4.2.1".into()), Some("4.1"), Some("4.2.1")));
        assert!(!verified(Ok("4.2.1".into()), None, Some("4.2.1")));
    }

    #[test]
    fn registry_is_deterministic() {
        let r = PluginRegistry::default();
        let ids = r.seam_ids();
        assert_eq!(
            ids,
            vec!["seam:graphcut-v1".to_string(), "seam:simple-v1".to_string()]
        );
        let _ = r.seam_by_id("simple").unwrap();
        let _ = r.seam_by_id("seam:simple-v1").unwrap();
        let _ = r.seam_by_id("graphcut").unwrap();
        let _ = r.seam_by_id("seam:graphcut-v1").unwrap();

        let sem = r.semantic_ids();
        assert_eq!(sem, vec!["semantic:empty-v1".to_string()]);
        let _ = r.semantic_by_id("empty").unwrap();
        let _ = r.semantic_by_id("semantic:empty-v1").unwrap();

        let blend = r.blend_ids();
        assert_eq!(blend, vec!["blend:enblend-v1".to_string()]);
        let _ = r
            .blend_by_id_with_api("enblend", BLEND_ADAPTER_API_MAJOR)
            .unwrap();

        let cp = r.cpgen_ids();
        assert_eq!(
            cp,
            vec![
                "cpgen:empty-v1".to_string(),
                "cpgen:external-json-v1".to_string()
            ]
        );
        let _ = r
            .cpgen_by_id_with_api("empty", CP_GENERATOR_API_MAJOR)
            .unwrap();
        let _ = r
            .cpgen_by_id_with_api("external-json", CP_GENERATOR_API_MAJOR)
            .unwrap();
    }

    #[test]
    fn unknown_plugin_errors_nicely() {
        let r = PluginRegistry::default();
        let err = r.seam_by_id("nope").err().unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("unknown seam plugin"), "{s}");
    }

    #[test]
    fn version_negotiation_rejects_incompatible_api() {
        let r = PluginRegistry::default();
        let err = r
            .seam_by_id_with_api("simple", SEAM_FINDER_API_MAJOR + 1)
            .err()
            .unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("incompatible seam plugin"), "{s}");
        assert!(s.contains("api_major"), "{s}");
    }

    #[test]
    fn semantic_unknown_plugin_errors_nicely() {
        let r = PluginRegistry::default();
        let err = r.semantic_by_id("nope").err().unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("unknown semantic plugin"), "{s}");
    }

    #[test]
    fn semantic_version_negotiation_rejects_incompatible_api() {
        struct P;
        impl SemanticMaskPlugin for P {
            fn descriptor(&self) -> SemanticMaskPluginDescriptor {
                SemanticMaskPluginDescriptor {
                    id: "semantic:test-v1",
                    supported_api_majors: &[SEMANTIC_MASK_API_MAJOR],
                    output_version: 1,
                    capabilities: &["deterministic"],
                }
            }

            fn compute_masks(
                &self,
                _ctx: &SemanticMaskContext<'_>,
            ) -> Result<BTreeMap<u32, aurastitch_core::render::MaskImage>, aurastitch_core::Error>
            {
                Ok(BTreeMap::new())
            }
        }

        let mut r = PluginRegistry::default();
        r.register_semantic(P);
        let err = r
            .semantic_by_id_with_api("semantic:test-v1", SEMANTIC_MASK_API_MAJOR + 1)
            .err()
            .unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("incompatible semantic plugin"), "{s}");
        assert!(s.contains("api_major"), "{s}");
    }

    #[test]
    fn mock_plugin_supports_multiple_api_majors() {
        struct Mock;
        impl SeamFinderPlugin for Mock {
            fn descriptor(&self) -> SeamFinderPluginDescriptor {
                SeamFinderPluginDescriptor {
                    id: "seam:mock-v1",
                    supported_api_majors: &[1, 2],
                    output_version: 7,
                    capabilities: &["deterministic"],
                }
            }

            fn compute_seam(
                &self,
                _ctx: &aurastitch_core::seam::SeamContext<'_>,
            ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error> {
                Err(aurastitch_core::Error::InvalidProjectFile {
                    message: "not implemented".to_string(),
                })
            }
        }

        let mut r = PluginRegistry::default();
        r.register_seam(Mock);
        let p1 = r.seam_by_id_with_api("seam:mock-v1", 1).unwrap();
        assert_eq!(p1.descriptor.id, "seam:mock-v1");
        assert_eq!(p1.negotiated_api_major, 1);
        let p2 = r.seam_by_id_with_api("seam:mock-v1", 2).unwrap();
        assert_eq!(p2.negotiated_api_major, 2);
        assert!(p2
            .descriptor
            .cache_signature(p2.negotiated_api_major)
            .contains("out_v=7"));
    }

    #[test]
    fn blend_version_negotiation_rejects_incompatible_api() {
        let r = PluginRegistry::default();
        let err = r
            .blend_by_id_with_api("blend:enblend-v1", BLEND_ADAPTER_API_MAJOR + 1)
            .err()
            .unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("incompatible blend adapter"), "{s}");
        assert!(s.contains("api_major"), "{s}");
    }

    #[test]
    fn cpgen_version_negotiation_rejects_incompatible_api() {
        let r = PluginRegistry::default();
        let err = r
            .cpgen_by_id_with_api("cpgen:empty-v1", CP_GENERATOR_API_MAJOR + 1)
            .err()
            .unwrap();
        let s = format!("{err:#}");
        assert!(s.contains("incompatible cp generator"), "{s}");
        assert!(s.contains("api_major"), "{s}");
    }
}
