//! Composition-root backend bundle. Concrete adapters are feature-gated and are
//! only registered here; no engine or frontend crate depends on them directly.

use retro_engine::{Engine, EngineBuilder};

pub fn register(engine: &mut EngineBuilder) -> Result<(), retro_engine::SessionError> {
    #[cfg(feature = "chip8")]
    {
        use std::sync::Arc;
        engine.register_architecture(Arc::new(retro_platform_chip8::Chip8Architecture))?;
        engine.register_toolchain(Arc::new(retro_toolchain_chip8::Chip8Toolchain))?;
        engine.register_platform(Arc::new(retro_platform_chip8::Chip8Adapter))?;
    }
    #[cfg(feature = "qwen8080")]
    {
        use std::sync::Arc;
        engine.register_architecture(Arc::new(retro_platform_qwen8080::Qwen8080Architecture))?;
        engine.register_architecture(Arc::new(retro_platform_qwen8080::Z80Architecture))?;
        engine.register_toolchain(Arc::new(retro_toolchain_qwen8080::Qwen8080Toolchain))?;
        engine.register_toolchain(Arc::new(retro_toolchain_z80::Z80Toolchain))?;
        engine.register_platform(Arc::new(retro_platform_qwen8080::Qwen8080Adapter))?;
    }
    let _ = engine;
    Ok(())
}

pub fn engine() -> Result<Engine, retro_engine::SessionError> {
    let mut builder = Engine::builder();
    register(&mut builder)?;
    Ok(builder.build())
}
