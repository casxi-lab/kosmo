//! Helpers shared by the integration tests of `kosmo-surface`.

#![allow(dead_code, reason = "each test file uses some of the helpers")]

use kosmo_surface::{
    BufferKey, Input, Limits, Outcome, Output, Rejection, SessionKey, SessionQuotas, SurfaceKey,
    Surfaces, ViewKey,
};
use kosmo_types::{BufferDesc, Damage, PixelFormat};

/// The result of a helper or a test.
pub type Checked<T = ()> = Result<T, String>;

pub fn session(n: u64) -> SessionKey {
    SessionKey::new(n)
}

pub fn surface(n: u64) -> SurfaceKey {
    SurfaceKey::new(n)
}

pub fn buffer(n: u64) -> BufferKey {
    BufferKey::new(n)
}

pub fn view(n: u64) -> ViewKey {
    ViewKey::new(n)
}

pub fn rgba_desc(width: u32, height: u32) -> Checked<BufferDesc> {
    BufferDesc::new(width, height, width * 4, PixelFormat::Rgba8Premul)
        .map_err(|e| format!("{e:?}"))
}

pub fn full_damage(desc: BufferDesc) -> Damage {
    let mut damage = Damage::new(desc);
    damage.add(0, 0, desc.width(), desc.height());
    damage
}

pub fn rect_damage(desc: BufferDesc, x: u32, y: u32, w: u32, h: u32) -> Damage {
    let mut damage = Damage::new(desc);
    damage.add(x, y, w, h);
    damage
}

pub fn core() -> Checked<Surfaces> {
    Surfaces::new(Limits::DEFAULT).map_err(|e| format!("{e:?}"))
}

pub fn core_with(limits: Limits) -> Checked<Surfaces> {
    Surfaces::new(limits).map_err(|e| format!("{e:?}"))
}

pub fn accept(core: &mut Surfaces, input: Input) -> Checked<Vec<Output>> {
    match core.step(input) {
        Outcome::Accepted(outputs) => Ok(outputs),
        Outcome::Rejected(r) => Err(format!("expected Accepted, got Rejected({r:?})")),
    }
}

pub fn accept_all(core: &mut Surfaces, inputs: impl IntoIterator<Item = Input>) -> Checked {
    for input in inputs {
        let _ = accept(core, input)?;
    }
    Ok(())
}

/// Steps `core` with `input`, asserting it returns `Rejected(expected)`
/// and leaves the entire `Surfaces` state identical to before the call.
pub fn assert_rejected(core: &mut Surfaces, input: Input, expected: Rejection) -> Checked {
    let before = core.clone();
    let outcome = core.step(input);
    if outcome != Outcome::Rejected(expected) {
        return Err(format!(
            "expected Rejected({expected:?}), got {outcome:?} for {input:?}"
        ));
    }
    if core != &before {
        return Err(format!("rejected input {input:?} mutated Surfaces state"));
    }
    Ok(())
}

pub fn create_session(s: u64) -> Input {
    Input::CreateSession {
        session: session(s),
        quotas: None,
    }
}

pub fn create_session_with(s: u64, quotas: SessionQuotas) -> Input {
    Input::CreateSession {
        session: session(s),
        quotas: Some(quotas),
    }
}

pub fn create_buffer(s: u64, b: u64, desc: BufferDesc) -> Input {
    Input::CreateBuffer {
        session: session(s),
        buffer: buffer(b),
        desc,
    }
}

pub fn create_surface(s: u64, u: u64) -> Input {
    Input::CreateSurface {
        session: session(s),
        surface: surface(u),
    }
}

pub fn attach_view(s: u64, u: u64, v: u64, width: u32, height: u32) -> Input {
    Input::AttachAppView {
        session: session(s),
        surface: surface(u),
        view: view(v),
        width,
        height,
    }
}

pub fn commit(s: u64, u: u64, seq: u64, b: u64, damage: Damage) -> Input {
    Input::Commit {
        session: session(s),
        surface: surface(u),
        seq,
        buffer: buffer(b),
        damage,
    }
}

pub fn latch(u: u64) -> Input {
    Input::Latch {
        surface: surface(u),
    }
}

pub fn complete_copy(b: u64) -> Input {
    Input::CompleteCopy { buffer: buffer(b) }
}

pub fn fail_copy(b: u64) -> Input {
    Input::FailCopy { buffer: buffer(b) }
}

pub fn detach_view(s: u64, u: u64) -> Input {
    Input::DetachAppView {
        session: session(s),
        surface: surface(u),
    }
}

pub fn destroy_buffer(s: u64, b: u64) -> Input {
    Input::DestroyBuffer {
        session: session(s),
        buffer: buffer(b),
    }
}

pub fn destroy_surface(s: u64, u: u64) -> Input {
    Input::DestroySurface {
        session: session(s),
        surface: surface(u),
    }
}

pub fn close_session(s: u64) -> Input {
    Input::CloseSession {
        session: session(s),
    }
}
