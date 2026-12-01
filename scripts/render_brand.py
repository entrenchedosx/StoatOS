"""Render reviewable StoatOS artwork from the shared vector mark (Pillow)."""

from pathlib import Path
import xml.etree.ElementTree as ET

from PIL import Image, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parent.parent
BRAND = ROOT / "assets/brand"
FONT = ROOT / "assets/fonts/Inter-SemiBold.ttf"
NS = "http://www.w3.org/2000/svg"
ET.register_namespace("", NS)


def logo(size):
    scale = size * 4 / 96
    image = Image.new("RGBA", (size * 4, size * 4))
    draw = ImageDraw.Draw(image)
    for element in ET.parse(BRAND / "stoat-mark.svg").getroot():
        attr = element.attrib
        if element.tag.endswith("}rect"):
            x, y, w, h, radius = (int(attr[key]) * scale for key in ("x", "y", "width", "height", "rx"))
            draw.rounded_rectangle((x, y, x + w, y + h), radius=radius, fill=attr["fill"])
        else:
            points = [tuple(int(coordinate) * scale for coordinate in point.split(",")) for point in attr["points"].split()]
            draw.polygon(points, fill=attr["fill"])
    return image.resize((size, size), Image.Resampling.LANCZOS)


def vector_variants():
    for name, ink in [("light", "#17352b"), ("dark", "#f3eee0")]:
        svg = ET.parse(BRAND / "stoat-mark.svg").getroot()
        svg.set("viewBox", "0 0 346 96")
        word = ET.SubElement(svg, f"{{{NS}}}text", {
            "x": "112", "y": "67", "fill": ink, "font-family": "Inter, sans-serif", "font-weight": "600", "font-size": "58",
        })
        word.text = "StoatOS"
        ET.indent(svg)
        ET.ElementTree(svg).write(BRAND / f"stoatos-{name}.svg", encoding="utf-8")

    svg = ET.parse(BRAND / "stoat-mark.svg").getroot()
    for element in svg:
        element.set("fill", "white" if element.get("id") in {"body", "tail"} else "black")
    ET.indent(svg)
    ET.ElementTree(svg).write(BRAND / "stoat-monochrome.svg", encoding="utf-8")


def main():
    vector_variants()
    for size in (16, 24, 32, 48, 256):
        logo(size).save(BRAND / f"stoat-{size}.png", optimize=True)
    logo(48).save(BRAND / "favicon.ico", sizes=[(16, 16), (32, 32), (48, 48)])

    wordmark = Image.new("RGB", (640, 360), "#17241e")
    mark = logo(92)
    wordmark.paste(mark, (274, 88), mark)
    ImageDraw.Draw(wordmark).text((320, 227), "StoatOS", font=ImageFont.truetype(FONT, 42), fill="#f3eee0", anchor="mm")
    wordmark.save(BRAND / "boot-splash.png", optimize=True)


if __name__ == "__main__":
    main()
