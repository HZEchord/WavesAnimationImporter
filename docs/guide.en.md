# WavesAnimationImporter Beginner's Guide

[繁體中文](新手教學.md) | English | [日本語](guide.ja.md)

> This project is still at an early stage, and features continue to change.
> If something is unstable or does not look right, it is most likely an area we are still improving. Thank you for bearing with us.
> Reports with a diagnostic log are welcome. Fixes may take some time, and we appreciate your patience and support.

Current version: 1.3.2. Version history: [updateInfo.md](updateInfo.md).

By the end of this guide, another Wuthering Waves character will be standing in front of your Rover and performing a motion, on your own screen.

What you need:

- A PC with Windows 10 or 11
- Wuthering Waves installed, **opened at least once, with all resources downloaded**
- A motion file (`.vmd`, `.fbx` or `.glb`). If you have none, start with the built-in idle motion

> Only you can see it. Other players cannot.
> Third-party mods may violate the game's terms of service. Use them at your own risk.
> This tool does not inject into the game or read game memory. It only writes WWMI mods. The game must run in DirectX 11.
> Do not redistribute models, textures, or motions exported from the game.

There are five steps:

1. First-time setup (only once)
2. Import characters from the game
3. Build the stage
4. Choose a motion
5. Apply it and check the result in the game

---

## Step 1: First-time setup

1. **Extract** the downloaded ZIP to a normal folder such as `D:\WAI`. Do not run it from inside the ZIP, and do not put it in `C:\Program Files`.
2. Run `WavesAnimationImporter.exe`. If Windows shows a blue warning, click "More info", then "Run anyway".
3. To switch the language, click **EN** at the top left.
4. Click "More Tools" at the top, then "Setup Wizard…". It opens by itself the first time.

![Setup Wizard](images/guide/en/01-setup.png)

| No. | Button | When to use it |
|---|---|---|
| 1 | Download XXMI | You do not have XXMI |
| 2 | Choose XXMI / WWMI Folder… | XXMI is installed but was not found |
| 3 | Open XXMI | Click the Wuthering Waves icon there and install WWMI |
| 4 | Check Again | After installing, to confirm the result |

When items 1 to 3 have all been found, click "Close".

If item 3 does not show your game, open the "System" tab, click "Browse…" next to the game folder, and choose the `Wuthering Waves Game` folder. It is saved automatically.

![Check that everything is ready, then start the game](images/guide/en/02-ready.png)

Once setup is complete:

- "Loader ready" appears at number 2.
- From now on, start the game with "Launch WuWa (WWMI)" at number 3. **Mods do not work when you start the game from the official launcher.**
- The game must run in DirectX 11.

---

## Step 2: Import characters from the game

A fresh installation has no characters to spawn. Read them from your own game files first. This also works for characters you do not own.

### Find the button

![Where to find Import from Game](images/guide/en/03-button.png)

| No. | Button | What it does |
|---|---|---|
| 1 | **Import from Game** | Reads the game files on your PC and imports **official characters**. **Start with this one** |
| 2 | Import Appearance Mod… | Imports **community models** you downloaded. Textures may be wrong, see "Advanced" below |

"Import from Game" only reads the game files and never changes them.

### Import a character

Click button 1 and wait for the scan to finish.

![Import characters](images/guide/en/03-import.png)

1. Type the character's name to search.
2. Tick the characters you want. You can pick several at once.
3. Click "Import Selected".

The first import downloads a small component (about 0.5 MB), so stay online. The character is then placed in the first free slot of the stage.

"As host, replaces" at the top right does not matter for spawned characters. Leave it as it is.

---

## Step 3: Build the stage

The stage decides who is on the field, who stands in front of them, and where.

![The stage](images/guide/en/04-stage.png)

1. **Host character**: the character you actually control in the game. The line below tells you who has to be on the field. **With anyone else on the field, nothing appears in the game.** Yangyang, Rover (Male), and Rover (Male, Outfit 2) are built in. Other imported characters can also be the host.
2. **Host motion**: we recommend "**Keep the game's own motion**" so you can still walk around. With any other choice, your character plays that motion instead.
3. **Spawned character**: the character you just imported.
4. **Spawned character's motion**: explained in the next step.
5. **Position map**: the blue dot is the host, the orange dot is the spawned character.
6. **Apply Stage to Game**: press this when everything is set.

For more than one spawned character, choose the first one, then click "＋ Spawn Character #2" above it and choose the next character and motion. Up to six are possible. Click a name to switch between them. To take one away, click "Clear This Slot" and press F10 in the game. There is no need to apply the stage again.

### Adjust the position

![Adjust the position](images/guide/en/06-position.png)

1. Click or drag on the map to move the character.
2. Forward distance, in centimetres. Try 120 first.
3. Facing: 180 faces the host, 0 looks the same way as the host.

**Two motion files made as a pair need no adjusting.** Choose one for the host and the other for the spawned character. Distance and facing are then set automatically and a green note appears. You can still move the sliders afterwards; "Align Again" restores the pair's position.

The position card also has "One-Click Auto Pose Align". To pick the contact target first, open "Calibrate → Bones & Attachment", choose the target, then run the same align. After changing attach mode, click "Apply Stage to Game" again.

---

## Step 4: Choose a motion

![Choose a motion](images/guide/en/05-motion.png)

1. **Motion**: pick one from the list. "Breathing idle" is built in and good for a first test.
2. **Pick Motion File…**: choose a `.vmd`, `.fbx` or `.glb` you downloaded. You can also put files in the `motions` folder next to the program. They appear in the list after a restart.

The "Play" tab has more options for when you need them:

- **Slot**: each character can have up to nine motions. Click box 2 in the grid and pick another motion, then switch between them with hotkeys in the game.
- **In place** (under "More character options"): keeps the character from moving away during the motion. Recommended for dances.
- **No-numpad mode**: required if your keyboard has no number pad. Most laptops need it.

"converted on apply" is normal and handled automatically. Motions marked "shared" were imported for another character and can be used directly.

To check the result first, click "3D Preview" at the bottom. It only shows bones and outline points, so missing textures are normal there. Drag with the left button to rotate, use the wheel to zoom.

![3D preview](images/guide/en/08-preview.png)

---

## Step 5: Apply and return to the game

![Apply to the game](images/guide/en/07-apply.png)

1. Click "Apply Stage to Game".
2. "Applied" means it worked. The next steps are listed right below it.

Back in the game:

1. Switch to the character you chose as "Host Actor".
2. Press **F10** to reload.
3. If the spawned character is not visible, press **Alt + Insert**.

Press F10 in the game again every time you apply the stage.

**If you only changed position, facing, an expression preset, or host visibility**, there is nothing to click: it updates by itself. Just press F10 in the game. After changing a character, a motion, attach mode, or eye follow, you must click "Apply Stage to Game".

### Common hotkeys

| Key | Action |
|---|---|
| F10 | Reload. Always press it after changing anything |
| Alt + Insert | Show or hide the spawned characters |
| Alt + Numpad 1 to 9 | Play the motion in that slot, press again to stop |
| Ctrl + Alt + 1 to 9 | The same, for No-numpad mode |
| F5 | Restart the motion |
| F7 | Turn the motion on or off. When off, the host returns to normal |
| Alt + ↑ / ↓ | Faster or slower |
| Alt + Home / End | With several spawned characters: show just one of them, or all |
| Alt + Numpad 0 | Open the in-game overlay. Ctrl + Alt + 0 also works |
| Ctrl + Alt + Insert | Cycle host visibility: all visible → hide head → penis only → hide all |
| Ctrl + Alt + M | Cycle expression presets |
| Ctrl + Alt + T | Turn "Solid up close" on or off. Tick it on the Play page first |

On the "Face" tab you can keep the spawned character looking at the host's face. That is the default. Changing it needs another stage apply. Expression presets update live; press F10 in the game.

---

## Advanced: Using a downloaded appearance mod

> **Warning: community models, as opposed to official ones, may still show wrong textures.**
> Every mod author works differently. You may see misplaced textures, wrong colours, white parts or a stretched body.
> For reliable results, import official characters with "Import from Game".

To give a spawned character a WWMI appearance you downloaded, click "Import Appearance Mod…".

![Import an appearance mod](images/guide/en/09-mod.png)

1. For an archive (`.zip`, `.rar`, `.7z`), click here. There is no need to extract it.
2. If it is already extracted, choose the folder here. Archives with a password must be extracted first.
3. Leave "Base skeleton" on "**Detect automatically**". The program compares the mod with the game's models to find the right character, and reads that character from the game if needed.
4. Click "Convert". This takes about 5 to 15 seconds.

If "Outfit / part toggles" appears, leaving it untouched keeps the mod author's default outfit. You can also use "Apply Nude Preset" or tick "Auto-apply nude preset on import".

After import, click "**Adjust Outfit Toggles…**" next to that character, change the switches, then click "Apply Toggles". The program rebakes from the original appearance file. If she is already on the stage, the stage is applied again. Press F10 in the game.

After the stage is applied, the original mod hotkeys can switch parts, dyes and sliders in the game. Keep the original archive or folder; do not delete or move it.

If an appearance texture uses the game's native shading alpha (about 102), it is no longer drawn as 40% transparent. Real veils still follow coverage alpha or the author's blend value.

After importing, **do not put the same appearance mod in `WWMI\Mods` as well**. The two would interfere with each other.

To change only the host's own appearance, use "Import Host Appearance…" next to the host character. This is also a community model and carries the same risk.

### When a community model has wrong textures

1. Update to the latest version, **import the mod again**, and apply the stage again. If the changelog says a re-import is required, do that as well.
2. Make sure `WWMI\Mods` contains no other active appearance mod for the same character. If there is a conflict, the program lists the mods when you apply the stage. To switch one off, add `DISABLED_` to the front of its folder name and press F10 in the game.
3. Import the official version of the same character with "Import from Game". If that one looks right, the community model is most likely incompatible.
4. When reporting it, include the mod's name and download page, a screenshot, and the file from "Export Diagnostic Log…".

---

## Saving, disabling and updating

**Save a stage**: click "+ Save This Stage" at the top of the "Play" tab. Next time, choose it from the list and click "Load & Apply".

**Pause all mods**: press F6 in the game. Press it again to bring them back.

**Remove it completely**: click "Mods" at the top, delete the folders starting with `WuWaBodyAnim`, then press F10 in the game. Your game files were never changed, so no repair is needed.

**Update the program**: it tells you about new versions when it starts. Click "Download, Update and Restart". Your characters, motions and settings are kept.

**After a big game update**: update WWMI in XXMI first. If new characters cannot be read, open the "System" tab and click "Sync Latest Keys Online".

---

## Troubleshooting

| Problem | What to do |
|---|---|
| Nothing appears in the game | Check in this order: the game was started from this program or XXMI, the character on the field matches "Host Actor", you pressed F10, you pressed Alt + Insert |
| The character appears, then vanishes | Spawned characters disappear when the host leaves the screen. Turn the camera back to the host |
| The character is completely white | No textures were read. Download all resources in the game, then **import the character again** and apply |
| A community model has broken textures or a stretched body | This risk still exists for community models. Follow "When a community model has wrong textures" |
| The character does not move | Press Alt + Numpad 1. On a laptop, tick "No-numpad mode", apply again, then press Ctrl + Alt + 1 |
| It still looks the same after updating | Apply the stage again, then press F10 in the game. The program also reminds you at startup when the stage is too old |
| An imported appearance is the host, but the game shows the original look | With "Keep the game's own motion", the original look is shown first. Press F7 to switch to the imported one. To always show it, choose another "Host Motion" |
| The host cannot walk | Set "Host Motion" to "Keep the game's own motion" and apply again |
| Ankles or hands look wrong | Click "More" at the bottom right of the "Play" tab, then "3D Bone Studio", select the joint in the picture, move the sliders, and apply again |
| "Import from Game" finds no characters | Check the game folder on the "System" tab, then click "Sync Latest Keys Online" |
| Outfit toggles changed, but the game still shows the old outfit | Click "Adjust Outfit Toggles…", apply, then press F10. If the source is missing, put the original file back |
| It stopped working after restarting the game | Start the game from this program or XXMI, not from the official launcher |

If nothing helps, click "Diagnostic Log" at the top, tick what went wrong, save, and send the file to the author together with a screenshot. Your Windows user name is masked automatically.

## Rules

- After applying, or after a live update, press **F10** in the game.
- After updating the program, or when the notes say a re-import is required, import that character or appearance again, then apply the stage.
- Do not put this program in `C:\Program Files`.
- Third-party mods may violate the game's terms of service. Use them at your own risk.
- Do not redistribute files exported from the game.
