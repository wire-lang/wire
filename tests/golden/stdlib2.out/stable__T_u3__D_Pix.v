`timescale 1ns / 1ns
module stable__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire _t4 = ~armed;
    wire [2:0] _t6;
    wire _t7 = x == _t6;
    always @(posedge pclk) begin
        if (prst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    delay__N_1__T_u3__D_Pix _i0 (.pclk(pclk), .prst(prst), .x(x), .y(_t6));
    assign y = _t4 | _t7;
endmodule
