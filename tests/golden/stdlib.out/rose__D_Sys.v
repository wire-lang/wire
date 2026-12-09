// rose::<Sys>  (<std>/root.wire)
`timescale 1ns / 1ns
module rose__D_Sys (
    input wire clk,
    input wire rst,
    input wire x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire delay_0_y;
    delay__N_1__T_bool__D_Sys delay_0 (.clk(clk), .x(x), .y(delay_0_y));
    always @(posedge clk) begin
        if (rst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    assign y = armed & x & ~delay_0_y;
endmodule
