use rune::{El, Image, ImageCache, SurfaceFit, Waker, el};

use crate::agent_status::Agent;

pub struct AgentIcons {
    workbench: Image,
    codex: Image,
    claude: Image,
    antigravity: Image,
    opencode: Image,
    kimi: Image,
}

impl AgentIcons {
    pub fn load(wake: Waker) -> Self {
        let cache = ImageCache::new(wake);
        Self {
            workbench: cache.load(&include_bytes!("../assets/Agent_Terminal_Transparent.png")[..]),
            codex: cache.load(&include_bytes!("../assets/agents/codex.png")[..]),
            claude: cache.load(&include_bytes!("../assets/agents/claude.png")[..]),
            antigravity: cache.load(&include_bytes!("../assets/agents/antigravity.png")[..]),
            opencode: cache.load(&include_bytes!("../assets/agents/opencode.png")[..]),
            kimi: cache.load(&include_bytes!("../assets/agents/kimi.png")[..]),
        }
    }

    pub fn workbench(&self) -> El {
        el().size(26.0, 26.0)
            .pixels_fit(self.workbench.pixels(), SurfaceFit::Fit)
            .a11y_hidden()
    }

    pub fn view(&self, agent: Agent, size: f32) -> El {
        let image = match agent {
            Agent::Codex => &self.codex,
            Agent::Claude => &self.claude,
            Agent::Antigravity => &self.antigravity,
            Agent::OpenCode => &self.opencode,
            Agent::Kimi => &self.kimi,
        };
        el().key("agent-icon")
            .size(size, size)
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
            .a11y_hidden()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_agent_icons_decode() {
        let icons = AgentIcons::load(std::sync::Arc::new(|| {}));
        for icon in [
            icons.workbench,
            icons.codex,
            icons.claude,
            icons.antigravity,
            icons.opencode,
            icons.kimi,
        ] {
            let [width, height] = icon.wait().expect("bundled PNG decodes");
            assert!(width >= 20 && height >= 20);
        }
    }
}
