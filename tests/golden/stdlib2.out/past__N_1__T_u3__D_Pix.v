`timescale 1ns / 1ns
module past__N_1__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg age;
    initial age = 1'd0;
    wire _t10 = 1'd1;
    wire _t11 = age == _t10;
    wire [2:0] _t4;
    wire [2:0] _t12 = {3{1'bx}};
    wire [2:0] _t13 = _t11 ? _t4 : _t12;
    wire [2:0] _t1 = _t13;
    wire [2:0] _t3 = x;
    wire _t5 = 1'd1;
    wire _t6 = age == _t5;
    wire _t7 = 1'd1;
    wire _t8 = age + _t7;
    wire _t9 = _t6 ? age : _t8;
    always @(posedge pclk) begin
        if (prst) begin
            age <= 1'd0;
        end else begin
            age <= _t9;
        end
    end
    delay__N_1__T_u3__D_Pix held (.pclk(pclk), .prst(prst), .x(_t3), .y(_t4));
    assign y = _t1;
endmodule
