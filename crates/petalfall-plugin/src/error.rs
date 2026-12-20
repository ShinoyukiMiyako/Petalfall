/// 本 crate 对外的错误。各模块自己的错误经 `#[from]` 汇进来，原因链原样保留。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Manifest(#[from] crate::manifest::ManifestError),
    #[error(transparent)]
    View(#[from] crate::view::ViewError),
    #[error(transparent)]
    Registry(#[from] crate::registry::RegistryError),
    #[error(transparent)]
    Module(#[from] crate::runtime::ModuleError),
    #[error(transparent)]
    Call(#[from] crate::runtime::CallError),
}
