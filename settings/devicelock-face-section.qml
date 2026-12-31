            // sailfish-faceunlock begin
            Column {
                width: parent.width

                SectionHeader {
                    text: qsTr("Face")
                }

                Label {
                    x: Theme.horizontalPageMargin
                    width: parent.width - 2*x
                    height: implicitHeight + Theme.paddingMedium
                    wrapMode: Text.Wrap

                    text: qsTr("Unlock the device using face recognition")

                    opacity: securityCodeSettings.set ? Theme.opacityHigh : Theme.opacityLow
                    font.pixelSize: Theme.fontSizeSmall
                    color: Theme.highlightColor
                }

                Item {
                    width: parent.width
                    height: Theme.paddingLarge
                }

                Button {
                    anchors.horizontalCenter: parent.horizontalCenter
                    preferredWidth: Theme.buttonWidthLarge
                    text: qsTr("Manage faces")
                    onClicked: pageStack.animatorPush(Qt.resolvedUrl("file:///usr/share/jolla-settings/pages/sailfish-faceunlock/FaceUnlockPage.qml"))
                }
            }
            // sailfish-faceunlock end
