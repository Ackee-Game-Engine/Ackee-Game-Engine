# A tiling water normal map for samples/panning_water_assets (made for the repository, CC0):
# the gradient of a sum of sine waves whose wave numbers are whole cycles across the tile, so
# it repeats with no seam.
import math, sys
from PIL import Image

N = 256
waves = [
    (3, 1, 0.9, 0.0), (1, 4, 0.7, 1.3), (5, -2, 0.45, 2.1), (-4, 3, 0.35, 0.7),
    (7, 5, 0.2, 2.9), (2, -7, 0.18, 4.0), (9, -1, 0.12, 5.2), (-6, -8, 0.1, 0.4),
]
img = Image.new("RGBA", (N, N))
px = img.load()
for y in range(N):
    for x in range(N):
        u, v = x / N, y / N
        dx = dy = 0.0
        for kx, ky, a, ph in waves:
            phase = 2 * math.pi * (kx * u + ky * v) + ph
            c = math.cos(phase) * a
            dx += c * kx
            dy += c * ky
        nx, ny, nz = -dx * 0.06, -dy * 0.06, 1.0
        l = math.sqrt(nx * nx + ny * ny + nz * nz)
        nx, ny, nz = nx / l, ny / l, nz / l
        px[x, y] = (int(round((nx * 0.5 + 0.5) * 255)), int(round((ny * 0.5 + 0.5) * 255)),
                    int(round((nz * 0.5 + 0.5) * 255)), 255)
img.save(sys.argv[1])
print("wrote", sys.argv[1])
