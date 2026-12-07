`timescale 1ns / 1ns
module Pop__N_8 (
    input wire [7:0] a,
    output wire [7:0] count
);
    wire [7:0] _t14 = 8'd0 + {7'd0, a[0]} + {7'd0, a[1]} + {7'd0, a[2]} + {7'd0, a[3]};
    wire [7:0] _t17 = _t14 + {7'd0, a[4]};
    wire [7:0] _t20 = _t17 + {7'd0, a[5]};
    wire [7:0] _t23 = _t20 + {7'd0, a[6]};
    assign count = _t23 + {7'd0, a[7]};
endmodule
