pub mod anim;
pub mod asset;
pub mod error;
pub mod field;
pub mod nav;
pub mod particle;
pub mod physics;
pub mod project;
pub mod scene;
pub mod sim;
pub mod spatial;
pub mod style;
pub mod tilemap;
pub mod water;

pub use anim::{
    AnimAssetSet, AnimClip, AnimFrame, AnimFrameEvent, AnimFsmState, Facing8, FacingMode,
    SocketPose,
};
pub use asset::{
    decode_oct_normal_rg8, encode_oct_normal_rg8, AlphaMask, AssetId, AssetRegistry, AtlasRect,
    BakedReliefV1, Collider2D, CompiledAsset25D, CompiledTileSet, GroupTintOverride,
    SceneSwatchTable, SemanticGroup, SocketDef, SubMesh25D, SurfaceEncoding, SwatchEntry,
    TileSetId, BAKED_RELIEF_VERSION, MAX_ATLAS_PAGE_SIZE, MAX_SWATCH_SLOTS,
};
pub use error::{EngineError, EngineResult, ErrorStage};
pub use field::{eval_wind_2d, FieldKernel25D, FieldKernelKind, WindFieldConfig};
pub use nav::find_path_25d;
pub use particle::{ParticleBurst25D, ParticleEmitter25D};
pub use physics::{
    colliders_overlap, has_line_of_sight, has_line_of_sight_with_runtime,
    pick_entity_at_stage_px, resolve_circle_against_tilemap,
    PickHit25D, PickLayer, SpatialHashGrid2D,
};
pub use project::{
    safe_resolve_in_project, sha256_bytes, sha256_hex, AssetManifestV5, BakedAssetManifestEntry,
    ProjectManifestV5, ProjectSceneEntry, ASSET_MANIFEST_VERSION, PROJECT_FORMAT_ID,
    PROJECT_SCHEMA_VERSION,
};
pub use scene::{
    BodyKind, EntityPlacement, PointLight25D, SceneDocument, SceneMetadata, CURRENT_SCHEMA_VERSION,
};
pub use sim::{
    ActionMap, ActiveHitbox, BlackboardValue, CombatState, DeterministicRng, EntityId, InputAction,
    InputFrame, SavedEntityRecord, SimEntity, SimSaveSnapshot, SimWorld, UiIntent,
};
pub use spatial::{
    compute_integer_present_fit, Camera25DConfig, CameraProjection, IntegerPresentFit,
    PerspectiveCameraMatrices, SubpixelCameraState, ViewportTransform, WorldPos25D, OVERSCAN_PX,
};
pub use style::{
    linear_rgb_to_oklab, linear_to_srgb_u8, oklab_distance_sq, parse_hex_rgb, srgb_to_oklab,
    srgb_u8_to_linear, LightingGrade, MaterialResponse, StyleDnaV5, TimeOfDay,
};
pub use tilemap::{
    MultiLayerTileMap, TileChunk, TileLayer, TileRuntimeDelta, TileTerrainRule, CHUNK_CELLS,
    CHUNK_SIZE,
};
pub use water::{
    default_gerstner_waves, eval_water_height, eval_water_normal, GerstnerWave, OceanSurfaceConfig,
    WaterRipple, WaterZone25D, MAX_ACTIVE_RIPPLES, MAX_GERSTNER_WAVES,
};
