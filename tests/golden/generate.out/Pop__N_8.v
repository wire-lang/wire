// Pop::<8>  (generate.wire)
`timescale 1ns / 1ns
module Pop__N_8 (
    input wire [7:0] a,
    output wire [7:0] count
);
    wire [7:0] count_t0 = 8'd0 + {7'd0, a[0]} + {7'd0, a[1]} + {7'd0, a[2]} + {7'd0, a[3]};
    wire [7:0] count_t1 = count_t0 + {7'd0, a[4]};
    wire [7:0] count_t2 = count_t1 + {7'd0, a[5]};
    wire [7:0] count_t3 = count_t2 + {7'd0, a[6]};
    assign count = count_t3 + {7'd0, a[7]};
endmodule
