//! Inline pictures as DrawingML.

use std::fmt::Write;

use super::xml::escaped;

/// One `<w:drawing>`; sizes in points.
#[derive(Debug, Clone, Copy)]
pub struct Drawing<'a> {
    /// Unique within the document.
    pub id: u32,
    pub alt: &'a str,
    pub width: f32,
    pub height: f32,
    /// Relationship of the bitmap, and of the SVG original if there is one.
    pub embed: &'a str,
    pub svg: Option<&'a str>,
}

const EMU_PER_POINT: f32 = 12700.0;

impl Drawing<'_> {
    /// Appends a complete run.
    pub fn write(&self, out: &mut String) {
        let (cx, cy) = (emu(self.width), emu(self.height));
        let id = self.id;
        let alt = escaped(self.alt);
        let _ = write!(
            out,
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
             <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
             <wp:docPr id=\"{id}\" name=\"Picture {id}\" descr=\"{alt}\"/>\
             <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
             <pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"Picture {id}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill>"
        );
        match self.svg {
            None => {
                let _ = write!(out, "<a:blip r:embed=\"{}\"/>", self.embed);
            }
            Some(svg) => {
                let _ = write!(
                    out,
                    "<a:blip r:embed=\"{}\"><a:extLst><a:ext uri=\"{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}\">\
                     <asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" \
                     r:embed=\"{svg}\"/></a:ext></a:extLst></a:blip>",
                    self.embed
                );
            }
        }
        let _ = write!(
            out,
            "<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/>\
             <a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr>\
             </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
        );
    }
}

fn emu(points: f32) -> i64 {
    ((points * EMU_PER_POINT) as i64).max(1)
}
