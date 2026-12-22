"""Döljer fliken Compositor i XFCE:s "Finjustering av fönsterhanteraren".

Fönstret beskrivs av XML inne i programfilen. Flikens synlighet ändras från True till f, med
mellanslag i sluttaggen så att filen behåller sin storlek. Känns programmet inte igen (ny
version) lämnas det orört: inställningen är ändå låst i xfwm4.xml.
"""
P = "/usr/bin/xfwm4-tweaks-settings"
data = open(P, "rb").read()
mark = data.find(b'id="use_compositing_check"')
box = data.rfind(b'<object class="GtkBox"', 0, mark)
old, new = b'<property name="visible">True</property>', b'<property name="visible">f</property   >'
assert len(old) == len(new)
at = data.find(old, box, mark)
if mark < 0 or box < 0 or at < 0 or data.count(b'id="use_compositing_check"') != 1:
    print("VARNING: Compositor-fliken kunde inte döljas, programmet ser annorlunda ut")
else:
    with open(P, "r+b") as f:
        f.seek(at)
        f.write(new)
    print("Compositor-fliken dold")
