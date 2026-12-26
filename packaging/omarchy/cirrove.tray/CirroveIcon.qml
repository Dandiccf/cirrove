import QtQuick
import QtQuick.Shapes
import qs.Commons
import qs.Commons as Commons

// Native vector rendering of Cirrove's symbolic silhouette so Omarchy's
// IconContentBounds measures exact ink bounds on the bar and PanelHero renders
// crisp analytical curves at any scale or theme color.
Item {
  id: root

  property real iconSize: Style.font.icon
  property color color: Commons.Color.bar.text

  width: iconSize
  height: iconSize
  implicitWidth: iconSize
  implicitHeight: iconSize

  Shape {
    width: 16
    height: 16
    scale: root.iconSize / 16
    transformOrigin: Item.TopLeft
    preferredRendererType: Shape.CurveRenderer
    antialiasing: true
    layer.enabled: true
    layer.samples: 4

    ShapePath {
      strokeWidth: 0
      strokeColor: "transparent"
      fillColor: root.color
      PathSvg {
        path: "M 12.59,2.13 A 7.45,7.45 0 1 0 15.09,10.30 A 1.15,1.15 0 0 0 12.90,9.59 A 5.15,5.15 0 1 1 11.17,3.94 A 1.15,1.15 0 0 0 12.59,2.13 Z"
      }
    }

    ShapePath {
      strokeWidth: 0
      strokeColor: "transparent"
      fillColor: root.color
      PathSvg {
        path: "M 5.95,8 A 2.05,2.05 0 1 0 10.05,8 A 2.05,2.05 0 1 0 5.95,8 Z"
      }
    }
  }
}
