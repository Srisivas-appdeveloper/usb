# Where the laptop advisor's entries come from

Every entry in `laptops.json` is taken from pages published by the laptop's
own maker. This file quotes the sentences each entry rests on. All pages
were read on 2026-11-29. Quotes from PDFs have their line breaks joined;
nothing else is changed.

Nothing here comes from forums, third-party sites or memory. Where a maker's
page could not be read, the entry leaves the field out and says so; see
"Not covered" at the end.

How the quotes were checked: each page was downloaded and the quote found
again in the saved text by a separate search. Dell's site refuses plain
downloads, so its pages were instead read twice, independently, through a
page-reading tool; both readings gave the same keys.

## Dell

- https://www.dell.com/support/kbdoc/en-us/000126121/access-uefi-bios-system-setup-from-windows-on-your-dell-system
  ("How to Enter BIOS or UEFI Setup on a Dell Computer", last modified 6 Oct 2026)
  - "As soon as the Dell logo appears, tap the F2 key about once per second."
  - "As soon as the Dell logo appears, tap the F12 key about once per second."
  - "Tap, do not hold."
  - Affected products listed include Alienware, G Series, Inspiron, Latitude, Vostro, XPS, Dell Plus, Dell Pro and Dell Pro Max.
- https://www.dell.com/support/kbdoc/en-us/000131655/how-to-install-ubuntu-linux-on-your-dell-pc
  - "When you see the Dell logo, press F12 repeatedly to open the Boot Menu."
  - "Under the Secure Boot section, go to Secure Boot and select Disabled."
  - "Modern Ubuntu versions (20.04 LTS and later) support Secure Boot. However, disabling Secure Boot may help avoid potential issues during installation, especially with certain older hardware configurations."
- https://www.dell.com/support/kbdoc/en-us/000189676/windows-10-how-to-enable-the-tpm-trusted-platform-module
  - "Look for one of the options below in the Security settings and ensure it is set to On or Enabled." The options listed: Intel Platform Trust Technology, Trusted Platform Module, TPM 2.0 Security, Firmware TPM.

## HP

HP's support site (support.hp.com) could not be read. Both entries rest on
one HP service guide each.

- https://kaas.hpcloud.hp.com/pdf-public/pdf_7742201_en-US-1.pdf
  (HP EliteBook 640 14 inch G10 Notebook PC, Maintenance and Service Guide)
  - "Turn on or restart the computer, and when the HP logo appears, press f9 to enter the Boot Device Options menu."
  - "For computers or tablets with keyboards attached, turn on or restart the computer or tablet, quickly press esc, and then press f9 for boot options."
  - "To start Computer Setup, turn on or restart the computer, and when the HP logo appears, press f10 to enter Computer Setup."
  - "Select Security, select TPM Embedded Security, and then follow the on-screen instructions."
- https://kaas.hpcloud.hp.com/pdf-public/pdf_13029787_en-US-1.pdf
  (HP Pavilion 15 Laptop PC, Maintenance and Service Guide, 2018)
  - "Turn on or restart the computer or tablet, quickly press esc, and then press f9 for boot options."
  - "Turn on or restart the computer, quickly press esc, and then press f10."
  - "Turn on or restart the computer, and when the HP logo appears, press f10 to enter Computer Setup."

## Lenovo

Lenovo's support site (support.lenovo.com) could not be read. The entries
rest on Lenovo's user guides.

- https://download.lenovo.com/pccbbs/mobiles_pdf/e14_gen5_e16_gen1_ug_en.pdf (ThinkPad E14 Gen 5 / E16 Gen 1)
  - "To change the startup sequence temporarily: 1. Restart the computer. When the logo screen is displayed, press F12."
  - "Select Security ➙ Security Chip and press Enter. The Security Chip submenu opens."
  - "Ensure that the security chip for TPM 2.0 is set to Active."
- https://download.lenovo.com/pccbbs/mobiles_pdf/t14s_gen3_x13_gen3_ug_en.pdf (ThinkPad T14s Gen 3 / X13 Gen 3)
  - The same F12 and Security Chip sentences.
- https://download.lenovo.com/pccbbs/mobiles_pdf/x1_carbon_gen13_ug_en.pdf (ThinkPad X1 Carbon Gen 13)
  - "Turn on or restart the computer. When the logo screen is displayed, press F1 repeatedly to enter the UEFI BIOS menu."
  - "For ThinkPad and ThinkBook computers: Press F1. • For Yoga and IdeaPad computers: Press F2."
  - "Note: If the system cannot boot from the selected drive, disable Secure Boot and try again. Ensure that you re-enable the feature after the operating system installation is complete."
- https://download.lenovo.com/consumer/mobiles_pub/ideapad_5itl_ug_en.pdf (IdeaPad 5 14"/15")
  - "When the Lenovo logo appears, press F12 (or Fn + F12) repeatedly."
  - "When the Lenovo logo appears on the screen, press F2 repeatedly." / "Note: For computers with hotkey mode enabled, press Fn + F2."
  - "Press the Novo button to open the Novo Button menu. From the menu, you can choose to open the UEFI/BIOS setup utility, the Boot menu, or the Windows startup options screen."
  - "Step 1. Turn off the computer. Step 2. Open the LCD screen and press the Novo button."
- https://download.lenovo.com/manual/legion7_16_7/user_guide/en/moreinfo_change_settings_BIOS.html (Legion 7 16" 7th Gen)
  - "Turn on or restart the computer." / "Press F12." / "From the boot device menu, select a boot device to start the computer."
- https://download.lenovo.com/pccbbs/pubs/legion_pro5_16irx9/ug/html_en/en/task_start_bios_setup.html (Legion Pro 5)
  - "When the Lenovo logo appears on the screen, press F2 repeatedly. Or enter Novo Button menu. Select UEFI/BIOS Setup."

## ASUS

- https://www.asus.com/us/support/faq/1013017/ (applies to "Notebook, Desktop, All-in-One PC, Gaming Handheld")
  - "When the device is completely shut down, persistently hold the [Esc] key on the keyboard and simultaneously press the [Power button] to boot up. Once the Boot menu screen appears, you may release the [Esc] key."
  - "After entering the BIOS configuration, press the [F8] key on your keyboard, or you can click on the [Boot Menu] option on the screen①."
  - "Enter the [Boot]② screen, select [Fast Boot]③, and then choose [Disabled]④ to turn off the Fast Boot feature."
  - "After entering the Secure Boot screen, select [Secure Boot Control]⑦ and then select [Disabled]⑧."
  - "The settings may vary slightly for each model."
- https://www.asus.com/global/support/faq/1008829/
  - "When the device is completely shut down, persistently hold the [F2] key on the keyboard and simultaneously press the [Power button] to boot up. Once the BIOS configuration screen appears, you may release the [F2] key."
- https://www.asus.com/support/faq/1046308/
  - "Go to [Advanced]⑥ tab, and then select [Trusted Computing]⑦."
  - "Select [Security Device Support]⑧, and then select [Enable]⑨ to enable the TPM function in the BIOS configuration."
  - "Note: If there is no Trusted Computing option in the Advanced tab, then it means your computer does not support to enable the TPM function in the BIOS configuration."

## Acer

Acer's answer pages (community.acer.com) could not be read. The entry rests
on Acer's manuals and guides for single models.

- https://global-download.acer.com/GDFiles/Document/User%20Manual/User%20Manual_Acer_2.0_A_A.pdf?acerid=638705420099879336&Step1=&Step2=&Step3=ASPIRE+A315-24P&OS=ALL&LC=en&BC=ACER&SC=PA_6 (Aspire 3 15)
- https://global-download.acer.com/GDFiles/Document/User%20Manual/User%20Manual_Acer_1.0_A_A.pdf?acerid=638483354919886724&Step3=SFG14-73T&OS=ALL&LC=en&BC=ACER&SC=PA_6 (Swift Go 14)
- https://global-download.acer.com/GDFiles/Document/User%20Manual%20W11/User%20Manual%20W11_Acer_1.0_A_A.pdf?acerid=637789324751544817&Step1=&Step2=&Step3=NITRO+AN515-55&OS=ALL&LC=en&BC=ACER&SC=PA_6 (Nitro 5)
- https://global-download.acer.com/GDFiles/Document/User%20Manual/User%20Manual_Acer_2.0_A_A.pdf?acerid=638707085482391210&Step1=&Step2=&Step3=PREDATOR+PHN16-71&OS=ALL&LC=en&BC=ACER&SC=AAP_5 (Predator Helios Neo 16)
  - All four: "To activate the BIOS utility, press F2 while the computer logo is being displayed."
- https://global-download.acer.com/GDFiles/Document/Lifecycle%20Ext.%20Guide/Lifecycle%20Ext.%20Guide_Acer_1.0_A_A.pdf?acerid=638730493332102142&Step1=&Step2=&Step3=NITRO+NL16-71G&OS=ALL&LC=en&BC=ACER&SC=PA_6 (Nitro NL16-71G)
- https://global-download.acer.com/GDFiles/Document/Lifecycle%20Ext.%20Guide/Lifecycle%20Ext.%20Guide_Acer_1.0_A_A.pdf?acerid=638436737940242942&Step1=&Step2=&Step3=ASPIRE+A16-51GM&OS=ALL&LC=en&BC=ACER&SC=PA_6 (Aspire A16-51GM)
  - Both: "To change boot device without entering the BIOS SETUP, you should enable F12 Boot Menu in BIOS SETUP first (please remember to save the configuration), after that you can press the <F12> key continuously when power on the unit, then select the boot device that you want to boot to."
  - "Secure Boot Enable or Disable secure boot check."
  - "Change TPM(TCM) State Disable or Enable the TPM."

## MSI

MSI's current support pages (msi.com) could not be read. The entry rests on
MSI's notebook documents.

- https://storage-asset.msi.com/global/picture/faq/10015790@2021-1004-0718-129240@kb_04202_en.pdf (MSI Notebook Knowledge Base No. 4202)
  - "Power on the system and press the "Delete" button continuously when the MSI logo shows up to enter the BIOS menu."
  - "Most MSI Notebook that supports Windows 10 system already set the TPM 2.0 "Enabled" by default."
  - "Select the "Security" or "Advanced" page and find the option "Trusted Computing"."
  - "Click on Trusted Computing and set the "Security Device Support" option to "Enabled" to enable the TPM."
- https://download-2.msi.com/archive/mnu_exe/nb/MS-1563_v1.1_English.pdf (notebook user guide)
  - "Power on the system. As soon as the first logo screen appears, press the DEL key immediately and enter the BIOS menu."
- https://storage-asset.msi.com/files/pdf/How_to_make_a_bootable_flash_disk_and_to_flash_BIOS_en.pdf (MSI NB FAE Team, 2016)
  - "Power on the notebook and press “F11” key to open the Boot Menu. Then, select to USB flash disk."
  - "Note 1: On some models, you may need to change the boot priority to show your USB device."
- https://asset.msi.com/global/picture/faq/10016371@2016-0309-0515-521101@FAQ_0000000001971_EN.pdf (MSI Notebook FAQ No. 01971, 2016)
  - "Press F11 key right after MSI logo shows up to open the boot menu, and then select to boot the system up with the inserted Windows 7 installation media."

## Microsoft Surface

- https://support.microsoft.com/en-us/surface/drivers-firmware/boot-surface-from-a-usb-device
  (applies to Surface Pro, Surface Laptop, Surface Go, Surface Studio, Surface Book)
  - "Press and hold the volume-down button on the Surface. While you're doing this, press and release the power button."
  - "The Microsoft or Surface logo appears on your screen. Continue to hold the volume-down button. Release the button when spinning dots appear beneath the logo."
  - "Make sure that Enable Boot from USB devices is On under Advanced options of the UEFI Boot configuration screen."
  - "Before you start, make sure you don't have any other USB devices connected to your Surface, including USB mouse devices, keyboards, or other storage drives. Surface will try to boot from any other connected USB devices."
- https://support.microsoft.com/en-us/surface/drivers-firmware/how-to-use-surface-uefi
  - "Press and hold the volume-up button on your Surface, and, at the same time, press and release the power button."
  - "You can also turn Secure Boot on or off and make other changes."

## Samsung

- https://www.samsung.com/us/support/answer/ANS10002820/ ("Boot your PC with a USB drive or other external media")
  - "First, completely shut down your computer. The boot selection menu will not be accessible if the PC is turned on using a low power or sleep mode."
  - "Next, press the Power button to turn on the PC, and then immediately and repeatedly press the F10 key until the boot menu appears."
  - "As an alternative to repeatedly pressing the F10 key, you can also try immediately pressing and holding the F10 key instead until the boot menu appears."
  - "Samsung can only provide support for the Windows operating system that ships with your PC."
- https://www.samsung.com/hk_en/support/computing/how-to-run-pc-diagnostics-on-your-samsung-galaxy-book6/
  - "Before the Samsung logo appears, press and release the F2 key repeatedly to enter BIOS."

## Framework

- https://knowledgebase.frame.work/how-do-i-boot-from-a-usb-drive-H1uzph2Ru
  - "You can tap the F12 key while booting to select your boot device."
  - "If your USB drive isn't showing up, while you are on the boot device selection screen, try unplugging the device and plugging it back in."
- https://guides.frame.work/Guide/Windows+11+Installation+on+the+Framework+Laptop+13/675?lang=en
  - "If you have an existing operating system installed on the laptop, you'll need to tap F12 repeatedly while booting in order to choose your USB Flash Drive to boot from."
- https://knowledgebase.frame.work/secure-boot-explained-H1LAQtzzyx
  - "Boot into BIOS by tapping F2 just before the Framework splash screen."
  - "Arrow down to Enforce Secure Boot. Press enter, select Disabled, press enter."
  - "If you are unsure, leave it enabled as it is defaulted to in the BIOS."
  - "Some live Linux USB ISOs, especially custom-built ones, may fail to boot unless Secure Boot is disabled or the bootloader is properly signed."

## Apple

- https://support.apple.com/en-us/102603 ("Mac startup key combinations")
  - "Option (⌥) or Alt: Start up to Startup Manager, which allows you to choose other available startup disks or volumes."
  - "Some key combinations don't work when your Mac is using a firmware password."
  - "Turn on your Mac and continue to press and hold the power button as your Mac starts up."
  - "Release the power button when you see the startup options screen, which shows your startup disks and a gear icon labeled Options."
- https://support.apple.com/en-us/102522 ("About Startup Security Utility on a Mac with the Apple T2 Security Chip")
  - "Use this feature to control whether your Mac can start up from external or removable media. The default, most secure setting is to disallow it."
  - "Start up from macOS Recovery." / "When you see the macOS utilities window in Recovery, choose Startup Security Utility from the Utilities menu in the menu bar."
- https://support.apple.com/en-us/111336 ("Use an external storage device as a Mac startup disk")
  - "If you're using a Mac with the Apple T2 Security Chip, use Startup Security Utility to allow your Mac to start up (boot) from external or removable media."

## Windows 11 requirements (the note shown with a Windows plan)

- https://learn.microsoft.com/en-us/windows/whats-new/windows-11-requirements
  - "System firmware: UEFI, Secure Boot capable."
  - "TPM: Trusted Platform Module (TPM) version 2.0."
- https://support.microsoft.com/en-us/windows/enable-tpm-2-0-on-your-pc-1fd5a332-360d-4f46-a1e7-ae6b0c90645c
  - "If you need to enable TPM, these settings are managed via the UEFI BIOS (PC firmware) and vary based on your device."

## Not covered

No maker's page that could be read states these, so the list does not:

- HP: ProBook, ZBook, Envy, Spectre and OMEN; Secure Boot settings; anything from support.hp.com.
- Lenovo: the boot-menu key of Yoga; where Secure Boot and the TPM setting are on IdeaPad, Legion and Yoga.
- Acer: the F12 boot menu on Swift and Predator specifically; whether a supervisor password is needed to change Secure Boot.
- MSI: a current page for the boot-menu key (F11 is from 2016 documents); Secure Boot.
- Samsung: Secure Boot and TPM settings; which Galaxy Book models the F10 page covers.
- Framework: the name of the TPM setting.
- Surface: the TPM setting on Surface Pro 4 and later.
- Apple: whether a Mac with Apple silicon can start Linux or Windows from a USB drive.
- ASUS: Zenbook, Vivobook, ROG and TUF by name.
