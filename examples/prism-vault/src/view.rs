use crate::{Notice, PrismVault, EYE};
use engine::{
    graphics::{alpha, fit_text, rgb, text_width, Canvas, DrawList},
    menus::{MenuCopy, Screen, Text, Theme},
    scene::{Camera, DirectionalLight, Material, MeshInstance, PointLight, Vec3},
};

const COPY: MenuCopy = MenuCopy {
    title: Text::new("Prism Vault", "프리즘 금고"),
    subtitle: Text::new(
        "Restore the vault's light circuit.",
        "금고의 빛 회로를 복구하세요.",
    ),
    results: Text::new("The vault lives", "깨어난 금고"),
};

const NAMES: [Text; 3] = [
    Text::new("Amber", "호박"),
    Text::new("Cyan", "청록"),
    Text::new("Violet", "보라"),
];

fn theme() -> Theme {
    Theme {
        background: alpha(rgb(0x080e19), 96),
        panel: rgb(0x111b2b),
        surface: rgb(0x223247),
        accent: rgb(0xffcc8a),
        text: rgb(0xfff3e2),
        muted: rgb(0xadbbd0),
    }
}

impl PrismVault {
    pub(crate) fn prepare_view(&mut self) {
        let eye = self.body.center + EYE;
        let direction = self.direction();
        let cosine = libm::cosf(self.camera.pitch);
        let target = eye + direction * cosine + Vec3::Y * libm::sinf(self.camera.pitch);
        let (eye, target) = match self.menu.screen() {
            Screen::Title => (Vec3(1.45, 1.98, 6.35), Vec3(-0.46, 1.32, -4.)),
            Screen::Results => (Vec3(-0.42, 1.67, -6.42), Vec3(0.12, 1.4, 4.5)),
            _ => (eye, target),
        };
        let camera = Camera {
            eye,
            target,
            up: Vec3::Y,
            aspect: (self.resize.0 as f32 / self.resize.1.max(1) as f32).clamp(0.4, 3.2),
            vertical_fov: 59_f32.to_radians(),
            near: 0.07,
            far: 32.,
        };
        let light = DirectionalLight {
            to_light: Vec3(-0.52, 1.0, 0.45),
            color: Vec3(1., 0.88, 0.70),
            intensity: 2.25,
            shadow_center: Vec3(0., 1.1, 0.),
            shadow_radius: 10.3,
            shadow_size: if cfg!(target_os = "none") { 512 } else { 1024 },
        };

        self.scene
            .begin(camera, light, 0.85, Vec3(0.016, 0.025, 0.046));
        self.scene.set_point_lights([
            PointLight {
                position: [0., 3.75, -4.9],
                color: [0.42, 0.67, 1.0],
                radius: 10.5,
                intensity: if self.aligned == 3 { 20.0 } else { 12.0 },
            },
            PointLight {
                position: [-0.7, 3.85, 2.4],
                color: [1.0, 0.83, 0.61],
                radius: 11.5,
                intensity: 20.0,
            },
        ]);

        self.zones
            .measure("Vault / PBR rooms and animated receivers", || {
                for display in &self.vault.scenery {
                    display.animation.submit(&mut self.scene, display.root);
                }
                for (index, receiver) in self.vault.receivers.iter().enumerate() {
                    let active = index < usize::from(self.aligned);
                    let selected = index == usize::from(self.aligned);
                    let animation = &receiver.display.animation;
                    for (_, node, material, mesh) in animation.model().parts() {
                        let transform = receiver.display.root * animation.transforms()[node];
                        let prism = material.name.starts_with("Prism");
                        let tint = if prism {
                            let local: Vec3 = material.albedo.into();
                            Vec3(
                                local.0 * receiver.tint.0,
                                local.1 * receiver.tint.1,
                                local.2 * receiver.tint.2,
                            ) * 0.62
                                + receiver.tint * 0.38
                        } else {
                            material.albedo.into()
                        };
                        let surface =
                            Material::new(tint, material.roughness, material.metallic, 0.);
                        let mut instance = MeshInstance::new(mesh, transform, surface);
                        instance.emission = if prism {
                            let boost = if active {
                                1.24
                            } else if selected {
                                0.63
                            } else {
                                0.18
                            };
                            let flicker = 0.9 + 0.1 * libm::sinf(animation.position() * 3.2);
                            receiver.tint * boost * flicker
                        } else {
                            material.emission.into()
                        };
                        self.scene.submit(instance);
                    }
                }
                let gate = &self.vault.gate;
                gate.animation.submit(&mut self.scene, gate.root);
            });
        self.frame = self.scene.frame();
    }

    pub(crate) fn draw_view(&self, canvas: &mut Canvas) {
        // Runtime retains the overlay while the menu and its dimensions stay unchanged.
        if self.menu.screen() != Screen::Playing && !self.menu_overlay_dirty.replace(false) {
            return;
        }
        canvas.clear(0);
        let (w, h) = self.resize;
        let theme = theme();
        canvas.paint(|draw| {
            if self.menu.screen() == Screen::Playing {
                self.draw_hud(draw, w, h, &theme);
            } else {
                self.menu.draw(
                    draw,
                    w,
                    h,
                    &theme,
                    &COPY,
                    self.checkpoint.is_some(),
                    Text::new(
                        "Three receivers aligned. The iris is open.",
                        "수신기 세 개 정렬 완료. 문이 열렸습니다.",
                    )
                    .in_locale(self.menu.locale()),
                );
            }
        });
    }

    fn draw_hud(&self, draw: &mut DrawList<'_, '_>, w: i32, h: i32, theme: &Theme) {
        if w < 150 || h < 108 {
            return;
        }
        let locale = self.menu.locale();
        let size = libm::roundf((h as f32 / 360.0).max(1.0) * self.menu.settings.text_scale) as i32;
        let size = size.clamp(1, (w / 180).clamp(1, 4));
        let margin = (w / 36).clamp(8, 24);
        let top = (h / 22).clamp(8, 17);
        let background = alpha(rgb(0x081119), 224);
        let panel_w = (235 + (size - 1) * 140).min(w - margin * 2);
        let panel_h = 26 + size * 21;
        let focus = self.focused_receiver();
        let colors = [rgb(0xffc086), rgb(0x83e6ff), rgb(0xe1b2ff)];
        draw.fill(margin, top, panel_w, panel_h, background);
        let next = usize::from(self.aligned);
        let objective = if next < 3 {
            NAMES[next].in_locale(locale)
        } else if self.gate_ticks < crate::GATE_OPEN_TICKS {
            Text::new("Iris opening", "문 열리는 중").in_locale(locale)
        } else {
            Text::new("Walk through the iris", "문으로 나가세요").in_locale(locale)
        };
        let category = if next < 3 {
            Text::new("NEXT RECEIVER", "다음 수신기")
        } else {
            Text::new("EXIT", "출구")
        };
        let line_x = margin + 12;
        draw.fill(
            margin,
            top,
            3,
            panel_h,
            colors.get(next).copied().unwrap_or(theme.accent),
        );
        fitted(
            draw,
            line_x,
            top + 6,
            panel_w - 24,
            size,
            category.in_locale(locale),
            theme.muted,
        );
        fitted(
            draw,
            line_x,
            top + 10 + size * 9,
            panel_w - 24,
            size,
            objective,
            theme.text,
        );
        for (index, color) in colors.into_iter().enumerate() {
            let x = line_x + index as i32 * 22;
            let y = top + panel_h - 8;
            draw.fill(
                x,
                y,
                16,
                3,
                alpha(color, if index < next { 255 } else { 75 }),
            );
        }

        let marker = focus
            .map(|index| colors[index])
            .unwrap_or(alpha(theme.text, 177));
        draw.fill(w / 2 - 6, h / 2, 4, 1, marker);
        draw.fill(w / 2 + 3, h / 2, 4, 1, marker);
        draw.fill(w / 2, h / 2 - 6, 1, 4, marker);
        draw.fill(w / 2, h / 2 + 3, 1, 4, marker);

        let y = h - margin - size * 9 - 12;
        let interaction = match focus {
            Some(index) if index == next => {
                if cfg!(target_os = "none") {
                    Text::new("B · Align receiver", "B · 수신기 정렬")
                } else {
                    Text::new(
                        "Enter / South button · Align receiver",
                        "엔터 / 아래 버튼 · 수신기 정렬",
                    )
                }
            }
            Some(index) if index < next => Text::new("Receiver aligned", "정렬 완료"),
            Some(_) => Text::new("Follow the receiver order", "수신기 순서를 따르세요"),
            None if cfg!(target_os = "none") && self.play_ticks < 290 && next == 0 => Text::new(
                "Left stick · Move     Right stick · Look",
                "왼쪽 스틱 · 이동     오른쪽 스틱 · 보기",
            ),
            None if self.play_ticks < 290
                && next == 0
                && self.menu.settings.rebindings.is_empty() =>
            {
                Text::new(
                    "WASD / Left stick · Move     Mouse / Q E / Right stick · Look",
                    "WASD / 왼쪽 스틱 · 이동     마우스 / Q E / 오른쪽 스틱 · 보기",
                )
            }
            None if cfg!(target_os = "none") => Text::new("+ · Pause", "+ · 일시 정지"),
            None => Text::new("Esc / Start · Pause", "Esc / Start · 일시 정지"),
        };
        let show_prompt = !matches!((focus, self.notice), (Some(index), Some(_)) if index < next);
        if show_prompt {
            centered(
                draw,
                w,
                y,
                size,
                interaction.in_locale(locale),
                background,
                theme.text,
            );
        }
        if let Some((notice, _)) = self.notice {
            let caption = match notice {
                Notice::Saved => Text::new(
                    "Receiver aligned. Checkpoint saved.",
                    "수신기를 정렬하고 진행 상황을 저장했습니다.",
                ),
                Notice::Restored => Text::new("Checkpoint restored.", "저장 지점에서 이어 합니다."),
                Notice::WrongOrder => Text::new(
                    "No signal. Align the indicated receiver first.",
                    "신호 없음. 표시된 수신기를 먼저 정렬하세요.",
                ),
                Notice::SaveFailed => Text::new(
                    "Receiver aligned. Checkpoint could not be written.",
                    "수신기는 정렬됐지만 저장하지 못했습니다.",
                ),
                Notice::Opening => Text::new(
                    "Circuit restored. The iris is opening.",
                    "회로 복구 완료. 문이 열립니다.",
                ),
            };
            centered(
                draw,
                w,
                if show_prompt { y - size * 10 - 16 } else { y },
                size,
                caption.in_locale(locale),
                background,
                theme.accent,
            );
        }
    }
}

fn fitted(
    draw: &mut DrawList<'_, '_>,
    x: i32,
    y: i32,
    width: i32,
    size: i32,
    text: &str,
    color: u32,
) {
    let text = fit_text(text, size, width);
    draw.text(x, y, size, text, color);
}

fn centered(
    draw: &mut DrawList<'_, '_>,
    w: i32,
    y: i32,
    size: i32,
    text: &str,
    bg: u32,
    color: u32,
) {
    let text = fit_text(text, size, w - 40);
    let width = text_width(text, size);
    let x = (w - width) / 2;
    draw.fill(x - 10, y, width + 20, size * 9 + 12, bg);
    draw.text(x, y + 6, size, text, color);
}
