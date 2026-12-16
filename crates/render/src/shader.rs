use naga::valid::{Capabilities, ValidationFlags, Validator};

/// Parsed and validated WGSL. Backends translate it to their own format.
pub struct Shader {
    /// Separate module so the ordinary pipelines retain their original SPIR-V requirements.
    pub mesh_variant: Option<Box<Shader>>,
    pub module: naga::Module,
    pub info: naga::valid::ModuleInfo,
    /// Content hash of the source (a key for caching compiled modules).
    pub hash: u64,
    pub push_constant_size: u32,
    /// Group 1 bindings: (binding, kind).
    pub buffers: Vec<(u32, BufferKind)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Uniform,
    StorageRead,
    StorageWrite,
    /// A top-level acceleration structure (`var x: acceleration_structure`), [`crate::Cmd::BindAccel`].
    Accel,
}

#[derive(Debug)]
pub struct ShaderError(pub String);

impl std::fmt::Display for ShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Shader {
    /// `name` only shows up in error messages.
    pub fn from_wgsl(name: &str, source: &str) -> Result<Shader, ShaderError> {
        // `enable` directives must come before any declaration, the prelude's included: a shader's
        // own (`enable wgpu_ray_query;`) goes up front, its line left blank so lines still count.
        let mut enables = String::new();
        let source: String = source
            .lines()
            .map(|l| {
                if l.trim_start().starts_with("enable ") && l.trim_end().ends_with(';') {
                    enables.push_str(l.trim());
                    enables.push(' ');
                    ""
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let full = format!("{enables}{}\n{}", crate::PRELUDE, source);
        let prelude_lines = crate::PRELUDE.lines().count() + 1;
        let module = naga::front::wgsl::parse_str(&full).map_err(|e| {
            let msg = e.emit_to_string(&full);
            ShaderError(format!("{name}: {} (line numbers include {prelude_lines} prelude lines)", msg))
        })?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .map_err(|e| ShaderError(format!("{name}: {}", e.emit_to_string(&full))))?;

        let mut push_constant_size = 0;
        let mut buffers = Vec::new();
        for (_, var) in module.global_variables.iter() {
            match var.space {
                naga::AddressSpace::Immediate => {
                    push_constant_size = module.types[var.ty].inner.size(module.to_ctx());
                }
                naga::AddressSpace::Handle if matches!(module.types[var.ty].inner, naga::TypeInner::AccelerationStructure { .. }) => {
                    if let Some(b) = var.binding.as_ref().filter(|b| b.group == 1) {
                        buffers.push((b.binding, BufferKind::Accel));
                    }
                }
                naga::AddressSpace::Uniform | naga::AddressSpace::Storage { .. } => {
                    let Some(b) = &var.binding else { continue };
                    if b.group != 1 {
                        continue;
                    }
                    let kind = match var.space {
                        naga::AddressSpace::Uniform => BufferKind::Uniform,
                        naga::AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE) => BufferKind::StorageWrite,
                        _ => BufferKind::StorageRead,
                    };
                    buffers.push((b.binding, kind));
                }
                _ => {}
            }
        }
        buffers.sort_by_key(|b| b.0);

        Ok(Shader { mesh_variant: None, module, info, hash: weft_noise::fnv(full.as_bytes()), push_constant_size, buffers })
    }
}
