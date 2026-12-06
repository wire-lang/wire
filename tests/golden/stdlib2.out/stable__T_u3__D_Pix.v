`timescale 1ns / 1ns
module stable__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire y
);
    reg armed;
    initial armed = 1'd0;
    wire _t4 = ~armed;
    wire [2:0] _t6;
    wire _t7 = x == _t6;
    wire _t8 = _t4 | _t7;
    wire _t1 = _t8;
    wire _t3 = 1'd1;
    wire [2:0] _t5 = x;
    always @(posedge pclk) begin
        if (prst) begin
            armed <= 1'd0;
        end else begin
            armed <= _t3;
        end
    end
    delay__N_1__T_u3__D_Pix _i0 (.pclk(pclk), .prst(prst), .x(_t5), .y(_t6));
    assign y = _t1;
endmodule
