`timescale 1ns / 1ns
module rose__D_Sys (
    input wire clk,
    input wire rst,
    input wire x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire _t4 = armed & x;
    wire _t6;
    wire _t7 = ~_t6;
    always @(posedge clk) begin
        if (rst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    delay__N_1__T_bool__D_Sys _i0 (.clk(clk), .rst(rst), .x(x), .y(_t6));
    assign y = _t4 & _t7;
endmodule
