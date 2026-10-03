//! The baked file, `<scene>.nav`: little-endian, written field by field so its bytes (and so
//! its hash) depend on nothing but the bake.
//!
//! ```text
//! "ACKNAV\0\0"  format version (u32)  input hash (u64)  settings  agent count (u32)
//! per agent:    its type, then a kind byte: 0 walking (tiles), 1 flying (grid)
//! walking:      tiles x, tiles z (i32), then per tile: tx, tz, vertices, polygons,
//!               one detail per polygon, ledges
//! flying:       origin, cell, dims, the occupancy words
//! ```
//!
//! Adjacency and links are not stored: they are rebuilt on load from the tiles and the scene's
//! links, whose hash is part of the input hash.

use glam::{IVec3, Vec3};

use crate::bake::{AgentNav, NavData};
use crate::config::{AgentType, BakeSettings, MAX_VERTS_PER_POLY};
use crate::detail::Detail;
use crate::fly::FlyGrid;
use crate::navmesh::NavMesh;
use crate::tile::{Ledge, NavTile, TilePoly};

/// The file's first eight bytes.
pub const MAGIC: &[u8; 8] = b"ACKNAV\0\0";

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        if self.at + n > self.bytes.len() {
            return Err(format!(
                "the navigation file ends early (at byte {})",
                self.at
            ));
        }
        let s = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }
    fn vec3(&mut self) -> Result<Vec3, String> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "a name is not UTF-8".to_owned())
    }
    fn count(&mut self, limit: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > limit {
            return Err(format!("a count of {n} is past {limit}"));
        }
        Ok(n)
    }
}

fn write_settings(w: &mut Writer, s: &BakeSettings) {
    w.f32(s.cell_size);
    w.f32(s.cell_height);
    w.u32(s.tile_size);
    w.vec3(s.bounds_min);
    w.vec3(s.bounds_max);
    w.u32(s.min_region_area);
    w.u32(s.merge_region_area);
    w.f32(s.max_edge_len);
    w.f32(s.max_edge_error);
    w.f32(s.detail_sample_dist);
    w.f32(s.detail_max_error);
    w.f32(s.fly_cell_size);
}

fn read_settings(r: &mut Reader<'_>) -> Result<BakeSettings, String> {
    Ok(BakeSettings {
        cell_size: r.f32()?,
        cell_height: r.f32()?,
        tile_size: r.u32()?,
        bounds_min: r.vec3()?,
        bounds_max: r.vec3()?,
        min_region_area: r.u32()?,
        merge_region_area: r.u32()?,
        max_edge_len: r.f32()?,
        max_edge_error: r.f32()?,
        detail_sample_dist: r.f32()?,
        detail_max_error: r.f32()?,
        fly_cell_size: r.f32()?,
    })
}

fn write_agent(w: &mut Writer, a: &AgentType) {
    w.str(&a.name);
    w.f32(a.radius);
    w.f32(a.height);
    w.f32(a.step_height);
    w.f32(a.max_slope);
    w.f32(a.drop_height);
    w.f32(a.climb_height);
    w.u8(a.fly as u8);
}

fn read_agent(r: &mut Reader<'_>) -> Result<AgentType, String> {
    Ok(AgentType {
        name: r.str()?,
        radius: r.f32()?,
        height: r.f32()?,
        step_height: r.f32()?,
        max_slope: r.f32()?,
        drop_height: r.f32()?,
        climb_height: r.f32()?,
        fly: r.u8()? != 0,
    })
}

fn write_tile(w: &mut Writer, t: &NavTile) {
    w.i32(t.tx);
    w.i32(t.tz);
    w.u32(t.verts.len() as u32);
    for &v in &t.verts {
        w.vec3(v);
    }
    w.u32(t.polys.len() as u32);
    for p in &t.polys {
        w.u8(p.count);
        w.u8(p.area);
        for k in 0..MAX_VERTS_PER_POLY {
            w.u16(p.verts[k]);
            w.u16(p.neis[k]);
        }
    }
    for d in &t.details {
        w.u32(d.verts.len() as u32);
        for &v in &d.verts {
            w.vec3(v);
        }
        w.u32(d.tris.len() as u32);
        for t in &d.tris {
            w.u8(t[0]);
            w.u8(t[1]);
            w.u8(t[2]);
        }
    }
    w.u32(t.ledges.len() as u32);
    for l in &t.ledges {
        w.vec3(l.point);
        w.vec3(l.outward);
    }
}

fn read_tile(r: &mut Reader<'_>) -> Result<NavTile, String> {
    let tx = r.i32()?;
    let tz = r.i32()?;
    let nv = r.count(1 << 16)?;
    let mut verts = Vec::with_capacity(nv);
    for _ in 0..nv {
        verts.push(r.vec3()?);
    }
    let np = r.count(1 << 15)?;
    let mut polys = Vec::with_capacity(np);
    for _ in 0..np {
        let mut p = TilePoly {
            verts: [0; MAX_VERTS_PER_POLY],
            neis: [0; MAX_VERTS_PER_POLY],
            count: r.u8()?,
            area: r.u8()?,
        };
        for k in 0..MAX_VERTS_PER_POLY {
            p.verts[k] = r.u16()?;
            p.neis[k] = r.u16()?;
        }
        if p.count as usize > MAX_VERTS_PER_POLY
            || p.verts[..p.count as usize]
                .iter()
                .any(|&v| v as usize >= nv)
        {
            return Err("a polygon names a vertex that is not there".to_owned());
        }
        polys.push(p);
    }
    let mut details = Vec::with_capacity(np);
    for _ in 0..np {
        let n = r.count(256)?;
        let mut dv = Vec::with_capacity(n);
        for _ in 0..n {
            dv.push(r.vec3()?);
        }
        let nt = r.count(512)?;
        let mut tris = Vec::with_capacity(nt);
        for _ in 0..nt {
            let t = [r.u8()?, r.u8()?, r.u8()?];
            if t.iter().any(|&i| i as usize >= n) {
                return Err("a detail triangle names a point that is not there".to_owned());
            }
            tris.push(t);
        }
        details.push(Detail { verts: dv, tris });
    }
    let nl = r.count(1 << 20)?;
    let mut ledges = Vec::with_capacity(nl);
    for _ in 0..nl {
        ledges.push(Ledge {
            point: r.vec3()?,
            outward: r.vec3()?,
        });
    }
    Ok(NavTile {
        tx,
        tz,
        verts,
        polys,
        details,
        ledges,
    })
}

/// The file's bytes.
pub fn write(data: &NavData) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(MAGIC);
    w.u32(crate::FORMAT_VERSION);
    w.u64(data.input_hash);
    write_settings(&mut w, &data.settings);
    w.u32(data.agents.len() as u32);
    for (agent, nav) in data.agents.iter().zip(&data.navs) {
        write_agent(&mut w, agent);
        match nav {
            AgentNav::Walk(mesh) => {
                w.u8(0);
                w.i32(mesh.tiles_x);
                w.i32(mesh.tiles_z);
                for t in &mesh.tiles {
                    write_tile(&mut w, t);
                }
            }
            AgentNav::Fly(grid) => {
                w.u8(1);
                w.vec3(grid.origin);
                w.f32(grid.cell);
                w.i32(grid.dims.x);
                w.i32(grid.dims.y);
                w.i32(grid.dims.z);
                w.u32(grid.solid.len() as u32);
                for &word in &grid.solid {
                    w.u64(word);
                }
            }
        }
    }
    w.0
}

/// Reads a file written by [`fn@write`]. The meshes still need [`NavData::connect`].
pub fn read(bytes: &[u8]) -> Result<NavData, String> {
    let mut r = Reader { bytes, at: 0 };
    if r.take(8)? != MAGIC {
        return Err("not a navigation file".to_owned());
    }
    let version = r.u32()?;
    if version != crate::FORMAT_VERSION {
        return Err(format!(
            "navigation format {version}, this engine reads {}",
            crate::FORMAT_VERSION
        ));
    }
    let input_hash = r.u64()?;
    let settings = read_settings(&mut r)?;
    let n = r.count(64)?;
    let mut agents = Vec::with_capacity(n);
    let mut navs = Vec::with_capacity(n);
    for a in 0..n {
        let agent = read_agent(&mut r)?;
        match r.u8()? {
            0 => {
                let tx = r.i32()?;
                let tz = r.i32()?;
                if tx <= 0 || tz <= 0 || (tx as i64 * tz as i64) > 1 << 20 {
                    return Err("a tile grid of no size".to_owned());
                }
                let mut tiles = Vec::with_capacity((tx * tz) as usize);
                for _ in 0..tx * tz {
                    tiles.push(read_tile(&mut r)?);
                }
                navs.push(AgentNav::Walk(NavMesh::new(
                    agent.clone(),
                    a as u32,
                    settings.clone(),
                    tiles,
                )));
            }
            1 => {
                let origin = r.vec3()?;
                let cell = r.f32()?;
                let dims = IVec3::new(r.i32()?, r.i32()?, r.i32()?);
                let words = r.count(1 << 26)?;
                let mut solid = Vec::with_capacity(words);
                for _ in 0..words {
                    solid.push(r.u64()?);
                }
                navs.push(AgentNav::Fly(FlyGrid {
                    origin,
                    cell,
                    dims,
                    solid,
                    version: 0,
                }));
            }
            k => return Err(format!("unknown agent kind {k}")),
        }
        agents.push(agent);
    }
    if r.at != bytes.len() {
        return Err("the navigation file has bytes past its end".to_owned());
    }
    Ok(NavData {
        input_hash,
        settings,
        agents,
        navs,
    })
}
