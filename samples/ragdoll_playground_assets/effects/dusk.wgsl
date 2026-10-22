// Dusk: the display picture tinted towards `tint` and darkened towards its corners, both by
// `strength` (params.values[0].x). Zero leaves the picture as it was.
fn effect(input: PostInput) -> vec4<f32> {
    let strength = params.values[0].x;
    let tint = params.values[1].rgb;
    let centred = input.uv - vec2<f32>(0.5);
    let vignette = 1.0 - strength * 0.6 * smoothstep(0.2, 0.75, length(centred));
    let colour = mix(input.color.rgb, input.color.rgb * tint, strength) * vignette;
    return vec4<f32>(colour, input.color.a);
}
