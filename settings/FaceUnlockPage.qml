import QtQuick 2.0
import Sailfish.Silica 1.0
import Nemo.DBus 2.0

// Face unlock page for Sailfish's Settings app.
//
// Talks to the sailfish-faceunlock daemon directly over D-Bus
// (org.sailfishos.fingerprint1): GetAll lists the enrolled faces, Enroll
// starts a capture with EnrollProgressChanged percentages, Remove deletes,
// Abort stops an enrollment in progress.
//
// While an enrollment runs, a 3D wireframe face (lat/long mesh on an
// ellipsoid, drawn with Canvas) rotates and is swept by a scanner line, the
// five capture points light up as samples are taken, and the text says what
// the camera is doing.
Page {
    id: page

    property var faces: []
    property bool enrolling: false
    property int progress: 0
    property int samplesTotal: 5
    property int samplesTaken: 0
    property string flash: ""
    property string hint: ""
    property string message: ""
    property bool failed: false
    property string modelsState: "checking"
    property int modelsPercent: 0

    readonly property bool modelsReady: modelsState === "ready"

    function refresh() {
        fpd.call("GetAll", [], function(result) {
            var keys = result
            if (Array.isArray(keys) && keys.length === 1 && Array.isArray(keys[0])) {
                keys = keys[0]
            }
            page.faces = (keys && keys.length !== undefined) ? keys : []
        }, function(error) {
            console.warn("faceunlock: GetAll failed: " + error)
        })
    }

    function nextKey() {
        var n = 1
        while (page.faces.indexOf("visage" + n) >= 0) {
            n++
        }
        return "visage" + n
    }

    function replyText(rc) {
        switch (rc) {
        case 0: return ""
        case 3: return qsTr("An operation is already in progress.")
        case 5: return qsTr("This name is already used.")
        case 7: return qsTr("No face enrolled.")
        case 8: return qsTr("Invalid name.")
        default: return qsTr("Failed (%1).").arg(rc)
        }
    }

    function startEnroll() {
        if (page.enrolling || !page.modelsReady) {
            return
        }
        var key = nextKey()
        page.progress = 0
        page.samplesTaken = 0
        page.flash = ""
        page.hint = ""
        page.failed = false
        page.message = ""
        fpd.call("Enroll", [key], function(rc) {
            if (rc !== 0 && rc !== undefined) {
                page.enrolling = false
                page.failed = true
                page.message = replyText(rc)
            }
        }, function(error) {
            page.enrolling = false
            page.failed = true
            page.message = qsTr("D-Bus error: %1").arg(error)
        })
        page.enrolling = true
    }

    function cancelEnroll() {
        if (page.enrolling) {
            fpd.call("Abort", [], function() {}, function() {})
        }
    }

    function removeFace(key) {
        page.failed = false
        page.message = ""
        fpd.call("Remove", [key], function(rc) {
            if (rc !== 0 && rc !== undefined) {
                page.failed = true
                page.message = replyText(rc)
            }
        }, function(error) {
            page.failed = true
            page.message = qsTr("D-Bus error: %1").arg(error)
        })
    }

    DBusInterface {
        id: fpd
        bus: DBus.SystemBus
        service: "org.sailfishos.fingerprint1"
        path: "/org/sailfishos/fingerprint1"
        iface: "org.sailfishos.fingerprint1"
        signalsEnabled: true

        // Nemo.DBus calls the handler named after the D-Bus signal, with the
        // first letter in lower case.
        function enrollProgressChanged(percent) {
            var taken = Math.round(percent * page.samplesTotal / 100)
            if (taken > page.samplesTaken && taken <= page.samplesTotal) {
                page.flash = qsTr("Picture %1 / %2 captured").arg(taken).arg(page.samplesTotal)
                flashTimer.restart()
            }
            page.progress = percent
            page.samplesTaken = taken
        }
        function added(key) {
            page.enrolling = false
            page.progress = 100
            page.samplesTaken = page.samplesTotal
            page.flash = ""
            page.failed = false
            page.message = qsTr("Face enrolled.")
            page.refresh()
        }
        function removed(key) {
            page.refresh()
        }
        function failed() {
            if (page.enrolling) {
                page.enrolling = false
                page.failed = true
                page.samplesTaken = 0
                page.message = qsTr("Failed: no face detected in time. Try again looking at the camera.")
            }
        }
        function aborted() {
            if (page.enrolling) {
                page.enrolling = false
                page.failed = true
                page.samplesTaken = 0
                page.message = qsTr("Enrollment cancelled.")
            }
        }
        function enrollHint(code) {
            switch (code) {
            case "dark":
                page.hint = qsTr("The face is too dark: move to a well-lit place.")
                break
            case "bright":
                page.hint = qsTr("The face is too bright: avoid strong direct light.")
                break
            case "noface":
                page.hint = qsTr("No face detected: look at the front camera.")
                break
            case "unclear":
                page.hint = qsTr("The picture is unclear: hold still and look at the camera.")
                break
            default:
                page.hint = ""
            }
        }
        function modelsChanged(state) {
            if (state.indexOf("downloading") === 0) {
                var parts = state.split(" ")
                page.modelsState = "downloading"
                page.modelsPercent = parseInt(parts[1]) || 0
            } else {
                page.modelsState = state
                if (state === "ready") {
                    page.failed = false
                    page.message = qsTr("Models installed.")
                }
            }
        }
    }

    Timer {
        id: flashTimer
        interval: 1600
        onTriggered: page.flash = ""
    }

    function refreshModels() {
        fpd.call("ModelStatus", [], function(state) {
            page.modelsState = state
        }, function(error) {
            console.warn("faceunlock: ModelStatus failed: " + error)
            page.modelsState = "missing"
        })
    }

    function fetchModels() {
        if (page.modelsState === "downloading") {
            return
        }
        page.modelsState = "downloading"
        page.modelsPercent = 0
        fpd.call("FetchModels", [], function(rc) {
            if (rc !== 0 && rc !== undefined) {
                page.modelsState = "failed"
            }
        }, function(error) {
            console.warn("faceunlock: FetchModels failed: " + error)
            page.modelsState = "failed"
        })
    }

    Component.onCompleted: {
        refresh()
        refreshModels()
    }

    onStatusChanged: {
        if (status === PageStatus.Active) {
            refresh()
            refreshModels()
        } else if (status === PageStatus.Deactivating) {
            cancelEnroll()
        }
    }

    Dialog {
        id: renameDialog

        property string faceKey: ""

        onOpened: nameField.text = faceKey

        Column {
            width: parent.width

            DialogHeader {
                title: qsTr("Rename face")
                acceptText: qsTr("Rename")
                cancelText: qsTr("Cancel")
            }

            TextField {
                id: nameField
                anchors {
                    left: parent.left
                    right: parent.right
                }
                label: qsTr("Face name")
                maximumLength: 64
                inputMethodHints: Qt.ImhNoPredictiveText
                EnterKey.onClicked: renameDialog.accept()
            }
        }

        onAccepted: {
            var newName = nameField.text.trim()
            if (newName.length === 0 || newName === renameDialog.faceKey) {
                return
            }
            fpd.call("RenameFace", [renameDialog.faceKey, newName], function(rc) {
                if (rc === 0 || rc === undefined) {
                    page.failed = false
                    page.message = qsTr("Face renamed.")
                    page.refresh()
                } else if (rc === 5) {
                    page.failed = true
                    page.message = qsTr("This name is already used.")
                } else {
                    page.failed = true
                    page.message = replyText(rc)
                }
            }, function(error) {
                page.failed = true
                page.message = qsTr("D-Bus error: %1").arg(error)
            })
        }
    }

    SilicaFlickable {
        anchors.fill: parent
        contentHeight: column.height + Theme.paddingLarge

        Column {
            id: column
            width: parent.width
            spacing: Theme.paddingMedium

            PageHeader {
                title: qsTr("Face")
            }

            // 3D wireframe face (face-shaped polygon mesh) with scanner sweep
            // and the five detection points. Geometry is built once in
            // buildFaceMesh(); each frame projects it with a small yaw
            // rotation and depth-based line weights.
            Canvas {
                id: mask
                anchors.horizontalCenter: parent.horizontalCenter
                width: parent.width
                height: Math.min(width * 0.80, Theme.itemSizeExtraLarge * 2.9)

                property real phase: 0
                property real sweep: 0
                property var segments: []
                property var vertices: []
                property color lineColor: page.enrolling ? Theme.highlightColor : Theme.secondaryColor

                Component.onCompleted: buildFaceMesh()

                // Face-space mesh: x left/right (-1..1), y top/chin (-1..1),
                // z towards the viewer. Rows give a skull-like contour, the
                // features are added as their own outlines.
                function buildFaceMesh() {
                    var segs = []
                    var verts = []

                    function depth(x, y) {
                        var r2 = (x / 0.98) * (x / 0.98) + (y / 1.08) * (y / 1.08)
                        var z = Math.sqrt(Math.max(0, 1 - r2)) * 0.85
                        // nose ridge and tip
                        var dx = x, dy = y - 0.14
                        z += 0.52 * Math.exp(-(dx * dx) / 0.012 - (dy * dy) / 0.035)
                        // eye sockets
                        var ex = Math.abs(x) - 0.34, ey = y + 0.08
                        z -= 0.13 * Math.exp(-(ex * ex) / 0.020 - (ey * ey) / 0.012)
                        // brow ridge
                        z += 0.05 * Math.exp(-((y + 0.24) * (y + 0.24)) / 0.010) * (1 - Math.exp(-(x * x) / 0.3))
                        // mouth
                        z -= 0.07 * Math.exp(-((y - 0.44) * (y - 0.44)) / 0.010 - (x * x) / 0.05)
                        return z
                    }
                    function P(x, y) {
                        return [x, y, depth(x, y)]
                    }
                    function seg(a, b) {
                        segs.push([a[0], a[1], a[2], b[0], b[1], b[2]])
                    }
                    function line(points) {
                        for (var i = 0; i + 1 < points.length; i++) {
                            seg(points[i], points[i + 1])
                        }
                    }
                    function loop(points) {
                        line(points.concat([points[0]]))
                    }

                    // Rows: [y, half-width]
                    var rows = [
                        [-0.96, 0.24], [-0.74, 0.56], [-0.48, 0.78], [-0.24, 0.86],
                        [0.0, 0.87], [0.24, 0.82], [0.46, 0.72], [0.68, 0.52], [0.88, 0.20]
                    ]
                    // Column fractions of the half-width (mirrored around 0).
                    var cols = [0.34, 0.68, 1.0]
                    var grid = []
                    for (var r = 0; r < rows.length; r++) {
                        var y = rows[r][0], hw = rows[r][1]
                        var row = []
                        for (var c = cols.length - 1; c >= 0; c--) {
                            row.push(P(-cols[c] * hw, y))
                        }
                        row.push(P(0, y))
                        for (var c2 = 0; c2 < cols.length; c2++) {
                            row.push(P(cols[c2] * hw, y))
                        }
                        grid.push(row)
                    }
                    // Horizontal edges, vertical edges, alternating diagonals.
                    for (var r2 = 0; r2 < grid.length; r2++) {
                        for (var i = 0; i + 1 < grid[r2].length; i++) {
                            seg(grid[r2][i], grid[r2][i + 1])
                        }
                        if (r2 + 1 < grid.length) {
                            for (var i2 = 0; i2 < grid[r2].length; i2++) {
                                seg(grid[r2][i2], grid[r2 + 1][i2])
                                if (i2 + 1 < grid[r2].length) {
                                    if ((r2 + i2) % 2 === 0) {
                                        seg(grid[r2][i2], grid[r2 + 1][i2 + 1])
                                    } else {
                                        seg(grid[r2][i2 + 1], grid[r2 + 1][i2])
                                    }
                                }
                            }
                        }
                    }
                    // Skull cap above the first row.
                    var cap = []
                    for (var a = 0; a <= 8; a++) {
                        var t = a / 8
                        var ang = Math.PI * (1 - t)  // from left to right over the top
                        cap.push(P(Math.cos(ang) * 0.24, -0.96 - Math.sin(ang) * 0.10))
                    }
                    line(cap)
                    for (var a2 = 0; a2 < cap.length; a2 += 2) {
                        seg(cap[a2], grid[0][Math.min(grid[0].length - 1, a2)])
                    }

                    // Eyes: almond loop + iris dot, both sides.
                    for (var side = -1; side <= 1; side += 2) {
                        var eye = []
                        for (var k = 0; k < 8; k++) {
                            var ea = k * Math.PI / 4
                            eye.push(P(side * 0.34 + Math.cos(ea) * 0.19, -0.08 + Math.sin(ea) * 0.075))
                        }
                        loop(eye)
                        // brow
                        line([
                            P(side * 0.15, -0.235), P(side * 0.30, -0.265),
                            P(side * 0.46, -0.245), P(side * 0.56, -0.20)
                        ])
                        // ear
                        loop([
                            P(side * 0.90, -0.18), P(side * 1.02, -0.08),
                            P(side * 1.03, 0.06), P(side * 0.90, 0.14)
                        ])
                    }
                    // Nose: bridge lines and nostril arcs.
                    line([P(0.05, -0.22), P(0.11, 0.02), P(0.15, 0.20)])
                    line([P(-0.05, -0.22), P(-0.11, 0.02), P(-0.15, 0.20)])
                    line([P(-0.15, 0.20), P(-0.09, 0.27), P(0, 0.29), P(0.09, 0.27), P(0.15, 0.20)])
                    // Mouth: outer lips and the line between them.
                    loop([
                        P(-0.24, 0.42), P(-0.09, 0.385), P(0, 0.40), P(0.09, 0.385), P(0.24, 0.42),
                        P(0.12, 0.47), P(0, 0.485), P(-0.12, 0.47)
                    ])
                    line([P(-0.20, 0.42), P(0, 0.425), P(0.20, 0.42)])

                    // Vertices (small dots on the grid points).
                    for (var vr = 0; vr < grid.length; vr++) {
                        for (var vc = 0; vc < grid[vr].length; vc++) {
                            verts.push(grid[vr][vc])
                        }
                    }

                    mask.segments = segs
                    mask.vertices = verts
                }

                onPaint: {
                    var segs = mask.segments
                    if (!segs || segs.length === 0) {
                        return
                    }
                    var ctx = getContext("2d")
                    ctx.clearRect(0, 0, width, height)

                    var w = width, h = height
                    var cx = w / 2, cy = h * 0.52
                    var S = Math.min(w * 0.36, h * 0.44)
                    var active = page.enrolling
                    var col = mask.lineColor

                    // Yaw oscillation around the vertical axis.
                    var rot = Math.sin(mask.phase * 2 * Math.PI) * (active ? 0.30 : 0.14)
                    var cosR = Math.cos(rot), sinR = Math.sin(rot)
                    var focal = 3.6

                    function project(x, y, z) {
                        var xr = x * cosR + z * sinR
                        var zr = -x * sinR + z * cosR
                        var k = focal / (focal - zr)
                        return [cx + xr * S * k, cy + y * S * k, zr]
                    }

                    // Scanner position in face-space y (-1.05 .. 1.05).
                    var sweepY = -1.05 + mask.sweep * 2.1

                    // Mesh edges.
                    for (var i = 0; i < segs.length; i++) {
                        var s = segs[i]
                        var a = project(s[0], s[1], s[2])
                        var b = project(s[3], s[4], s[5])
                        var za = (a[2] + b[2]) / 2
                        var depthA = Math.max(0, Math.min(1, (za + 0.3) / 1.3))
                        var midY = (s[1] + s[4]) / 2
                        var band = Math.max(0, 1 - Math.abs(midY - sweepY) * 7)
                        var alpha = active
                            ? Math.min(1, 0.28 + 0.40 * depthA + band * 0.55)
                            : 0.22 + 0.34 * depthA
                        ctx.strokeStyle = Qt.rgba(col.r, col.g, col.b, alpha)
                        ctx.lineWidth = active ? (0.9 + 0.7 * depthA + band * 0.9) : (0.8 + 0.5 * depthA)
                        ctx.beginPath()
                        ctx.moveTo(a[0], a[1])
                        ctx.lineTo(b[0], b[1])
                        ctx.stroke()
                    }

                    // Vertices as small dots.
                    var verts = mask.vertices
                    for (var v = 0; v < verts.length; v++) {
                        var q = project(verts[v][0], verts[v][1], verts[v][2])
                        var dv = Math.max(0, Math.min(1, (q[2] + 0.3) / 1.3))
                        ctx.fillStyle = Qt.rgba(col.r, col.g, col.b, (active ? 0.55 : 0.35) * (0.3 + 0.7 * dv))
                        ctx.beginPath()
                        ctx.arc(q[0], q[1], 1.4, 0, 2 * Math.PI)
                        ctx.fill()
                    }

                    // Scanner band.
                    if (active) {
                        var bandPos = project(0, sweepY, 0.45)
                        var bandTop = project(0, sweepY - 0.08, 0.45)
                        var bandBot = project(0, sweepY + 0.08, 0.45)
                        var grad = ctx.createLinearGradient(0, bandTop[1], 0, bandBot[1])
                        grad.addColorStop(0, Qt.rgba(col.r, col.g, col.b, 0))
                        grad.addColorStop(0.5, Qt.rgba(col.r, col.g, col.b, 0.24))
                        grad.addColorStop(1, Qt.rgba(col.r, col.g, col.b, 0))
                        ctx.fillStyle = grad
                        var halfW = S * 1.15
                        ctx.fillRect(cx - halfW, bandTop[1], halfW * 2, bandBot[1] - bandTop[1])
                        ctx.strokeStyle = Qt.rgba(col.r, col.g, col.b, 0.85)
                        ctx.lineWidth = 1.5
                        ctx.beginPath()
                        ctx.moveTo(cx - halfW, bandPos[1])
                        ctx.lineTo(cx + halfW, bandPos[1])
                        ctx.stroke()
                    }

                    // The five detection landmarks: two eyes, nose tip, two
                    // mouth corners; pulsing halos.
                    var marks = [
                        [-0.34, -0.08], [0.34, -0.08],
                        [0.0, 0.20],
                        [-0.24, 0.425], [0.24, 0.425]
                    ]
                    for (var m = 0; m < marks.length; m++) {
                        var mx = marks[m][0], my = marks[m][1]
                        var mz = 0.0
                        // approximate the same depth the surface uses
                        var rr = (mx / 0.98) * (mx / 0.98) + (my / 1.08) * (my / 1.08)
                        mz = Math.sqrt(Math.max(0, 1 - rr)) * 0.85
                        if (mx === 0.0) {
                            mz += 0.5
                        }
                        var p = project(mx, my, mz)
                        var pulse = 0.75 + 0.25 * Math.sin(mask.phase * 2 * Math.PI * 2 + m * 1.3)
                        var malpha = active ? 1.0 : 0.55
                        ctx.fillStyle = Qt.rgba(col.r, col.g, col.b, 0.20 * malpha * pulse)
                        ctx.beginPath()
                        ctx.arc(p[0], p[1], 9.0 * pulse, 0, 2 * Math.PI)
                        ctx.fill()
                        ctx.fillStyle = Qt.rgba(col.r, col.g, col.b, malpha)
                        ctx.beginPath()
                        ctx.arc(p[0], p[1], 3.2, 0, 2 * Math.PI)
                        ctx.fill()
                    }
                }
            }

            // Animation loop: only while the page is on screen.
            Timer {
                interval: 50
                repeat: true
                running: page.status === PageStatus.Active
                onTriggered: {
                    mask.phase = (mask.phase + 0.0045) % 1
                    if (page.enrolling) {
                        mask.sweep = (mask.sweep + 0.016) % 1
                    } else {
                        mask.sweep = 0.5
                    }
                    mask.requestPaint()
                }
            }

            // What the camera is doing right now.
            Label {
                visible: page.enrolling
                x: Theme.horizontalPageMargin
                width: parent.width - 2 * Theme.horizontalPageMargin
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: Theme.fontSizeMedium
                color: Theme.highlightColor
                text: qsTr("Analysing your face…")
            }

            Label {
                visible: page.enrolling
                x: Theme.horizontalPageMargin
                width: parent.width - 2 * Theme.horizontalPageMargin
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: Theme.fontSizeSmall
                color: Theme.secondaryHighlightColor
                text: qsTr("Look at the front camera and keep still: it captures %1 pictures to learn your face.").arg(page.samplesTotal)
            }

            // Why nothing progresses: too dark, no face, blurred picture...
            Label {
                visible: page.enrolling && page.hint.length > 0
                x: Theme.horizontalPageMargin
                width: parent.width - 2 * Theme.horizontalPageMargin
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: Theme.fontSizeSmall
                color: Theme.highlightColor
                text: page.hint
            }

            // One dot per captured sample.
            Row {
                visible: page.enrolling
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: Theme.paddingMedium

                Repeater {
                    model: page.samplesTotal
                    delegate: Rectangle {
                        width: Theme.itemSizeExtraSmall * 0.5
                        height: width
                        radius: width / 2
                        color: "transparent"
                        border.width: 2
                        border.color: Theme.highlightColor
                        scale: index < page.samplesTaken ? 1.0 : 0.6
                        opacity: index < page.samplesTaken ? 1.0 : 0.45
                        Behavior on scale { NumberAnimation { duration: 220; easing.type: Easing.OutBack } }
                        Behavior on opacity { NumberAnimation { duration: 220 } }

                        Rectangle {
                            anchors.centerIn: parent
                            width: parent.width * 0.55
                            height: width
                            radius: width / 2
                            color: Theme.highlightColor
                            visible: index < page.samplesTaken
                        }
                    }
                }
            }

            // "Cliché 2 / 5 capturé" flash when a sample is taken.
            Label {
                visible: page.flash.length > 0
                anchors.horizontalCenter: parent.horizontalCenter
                font.pixelSize: Theme.fontSizeSmall
                color: Theme.highlightColor
                text: page.flash
            }

            Label {
                visible: !page.enrolling && page.message.length === 0
                x: Theme.horizontalPageMargin
                width: parent.width - 2 * Theme.horizontalPageMargin
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: Theme.fontSizeSmall
                color: Theme.secondaryHighlightColor
                text: qsTr("Unlocks the phone with the front camera, like the fingerprint does. The security code remains available as a fallback.")
            }

            Label {
                visible: page.message.length > 0
                x: Theme.horizontalPageMargin
                width: parent.width - 2 * Theme.horizontalPageMargin
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                color: page.failed ? Theme.highlightColor : Theme.primaryColor
                text: page.message
            }

            Item { width: 1; height: Theme.paddingMedium }

            SectionHeader {
                text: qsTr("Enrolled faces")
            }

            Label {
                visible: page.faces.length === 0
                x: Theme.horizontalPageMargin
                text: qsTr("No face enrolled.")
                color: Theme.secondaryColor
            }

            Repeater {
                model: page.faces

                delegate: ListItem {
                    id: faceItem
                    width: page.width
                    contentHeight: Theme.itemSizeMedium
                    onClicked: {
                        renameDialog.faceKey = modelData
                        renameDialog.open()
                    }
                    menu: ContextMenu {
                        MenuItem {
                            text: qsTr("Rename")
                            onClicked: {
                                renameDialog.faceKey = modelData
                                renameDialog.open()
                            }
                        }
                        MenuItem {
                            text: qsTr("Delete")
                            onClicked: page.removeFace(modelData)
                        }
                    }

                    Label {
                        anchors {
                            left: parent.left
                            leftMargin: Theme.horizontalPageMargin
                            right: removeButton.left
                            rightMargin: Theme.paddingMedium
                            verticalCenter: parent.verticalCenter
                        }
                        text: modelData
                        truncationMode: TruncationMode.Fade
                    }

                    IconButton {
                        id: removeButton
                        anchors {
                            right: parent.right
                            rightMargin: Theme.horizontalPageMargin
                            verticalCenter: parent.verticalCenter
                        }
                        icon.source: "image://theme/icon-m-delete"
                        onClicked: page.removeFace(modelData)
                    }
                }
            }

            Item {
                width: parent.width
                height: Theme.paddingLarge
            }

            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                width: parent.width - 2 * Theme.horizontalPageMargin
                enabled: page.enrolling || page.modelsReady
                text: page.enrolling ? qsTr("Cancel") : qsTr("Add a face")
                onClicked: page.enrolling ? page.cancelEnroll() : page.startEnroll()
            }

            // Model files are downloaded on demand: InsightFace publishes
            // them for non-commercial research use only, so they are not
            // bundled in the package.
            Column {
                visible: !page.modelsReady
                width: parent.width
                spacing: Theme.paddingMedium

                SectionHeader {
                    text: qsTr("Recognition models")
                }

                Label {
                    x: Theme.horizontalPageMargin
                    width: parent.width - 2 * Theme.horizontalPageMargin
                    wrapMode: Text.Wrap
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.secondaryHighlightColor
                    text: qsTr("The face models are not installed yet. They are published by InsightFace (buffalo_s, ~127 MB, non-commercial research licence): github.com/deepinsight/insightface/releases/tag/v0.7")
                }

                ProgressBar {
                    visible: page.modelsState === "downloading"
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: parent.width - 2 * Theme.horizontalPageMargin
                    minimumValue: 0
                    maximumValue: 100
                    value: page.modelsPercent
                }

                Label {
                    visible: page.modelsState === "downloading"
                    anchors.horizontalCenter: parent.horizontalCenter
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.highlightColor
                    text: qsTr("Downloading the models… %1 %").arg(page.modelsPercent)
                }

                Label {
                    visible: page.modelsState === "failed"
                    x: Theme.horizontalPageMargin
                    width: parent.width - 2 * Theme.horizontalPageMargin
                    wrapMode: Text.Wrap
                    color: Theme.highlightColor
                    text: qsTr("The download failed. Check the network connection and try again.")
                }

                Button {
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: parent.width - 2 * Theme.horizontalPageMargin
                    enabled: page.modelsState !== "downloading"
                    text: page.modelsState === "downloading" ? qsTr("Downloading…") : qsTr("Download the models")
                    onClicked: page.fetchModels()
                }

                Item {
                    width: parent.width
                    height: Theme.paddingLarge
                }
            }
        }
    }
}
