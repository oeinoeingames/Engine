#version 460

layout(binding = 0) uniform sampler2D ui;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colorOut;

void main() {
    colorOut = texture(ui, uv);
}
