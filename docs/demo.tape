# The GIF at the top of the README, from the made-up demo data. The workflow "Demo GIF" renders it with vhs
# (https://github.com/charmbracelet/vhs) and commits docs/demo.gif; screenshots of a few moments go to shots/.

Output docs/demo.gif

Set Shell "bash"
Set FontSize 15
Set Width 1440
Set Height 820
Set Padding 18
Set Framerate 20
Set TypingSpeed 70ms
Set Theme "Catppuccin Mocha"

Hide
Type "export PS1='$ ' && clear"
Enter
Show

Type "cloudeck --demo --theme catppuccin"
Sleep 600ms
Enter
Sleep 3.5s
Screenshot shots/1-welcome.png

# the start page: the preview follows the side bar
Enter
Sleep 2s
Down@700ms 4
Sleep 1s
Screenshot shots/2-start-page.png
Up@300ms 4

# EC2 instances, the details of one
Enter
Sleep 2s
Type "d"
Sleep 3s
Screenshot shots/3-details.png
Escape
Sleep 800ms

# mark one, compare it with the next, then only what differs
Space
Sleep 600ms
Down
Sleep 400ms
Type "="
Sleep 3s
Type "D"
Sleep 2.5s
Screenshot shots/4-compare.png
Escape
Sleep 800ms

# everything with a tag, in every service
Type ":tag Project=acme-shop"
Sleep 700ms
Enter
Sleep 3s
Screenshot shots/5-tag.png

# the side bar off and on again
Type "b"
Sleep 1.5s
Type "b"
Sleep 1.5s
